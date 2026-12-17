//! Write-behind queue for best-effort, fire-and-forget writes.
//!
//! The proxy hot path (request logs, audit rows, session accounting, circuit
//! persistence, token `last_used`) must not pay for SQLite writes: the daemon
//! and the CLI are separate processes sharing one file, and a write can wait up
//! to `busy_timeout` (5s) for the other process's write lock. Jobs queued here
//! run on a dedicated thread, so request handlers never block on them.
//!
//! The thread deliberately shares the main connection rather than opening its
//! own: the routing-state cache is keyed on `PRAGMA data_version`, which changes
//! whenever *another* connection commits, so a second in-process connection
//! would invalidate that cache on every logged request.
//!
//! Reads that must observe queued writes (`recent_request_logs`, stats, ...)
//! call [`Database::flush_writes`] first.

use super::*;
use std::sync::mpsc;
use std::sync::OnceLock;
use std::time::Duration;

type Job = Box<dyn FnOnce(&Database) + Send + 'static>;

enum Msg {
    Job(Job),
    Flush(mpsc::SyncSender<()>),
}

/// How long [`Database::flush_writes`] waits for the queue to drain.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct WriteBehind {
    /// `Some(None)` once initialised but the thread could not be started.
    tx: OnceLock<Option<mpsc::Sender<Msg>>>,
}

fn spawn_writer(db: &Database) -> Option<mpsc::Sender<Msg>> {
    let writer_db = Database {
        conn: db.conn.clone(),
        routing_gen: db.routing_gen.clone(),
        // Never started: jobs call synchronous methods directly.
        writer: std::sync::Arc::new(WriteBehind::default()),
    };
    let (tx, rx) = mpsc::channel::<Msg>();
    std::thread::Builder::new()
        .name("xfade-db-writer".into())
        .spawn(move || {
            // Ends when every `Database` clone (and so every sender) is gone.
            for msg in rx {
                match msg {
                    Msg::Job(job) => {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            job(&writer_db)
                        }));
                    }
                    Msg::Flush(ack) => {
                        let _ = ack.send(());
                    }
                }
            }
        })
        .ok()?;
    Some(tx)
}

impl Database {
    /// Run `job` on the background writer. Falls back to running it inline if
    /// the writer thread is unavailable. Use only for best-effort writes whose
    /// result nobody needs.
    pub fn write_behind(&self, job: impl FnOnce(&Database) + Send + 'static) {
        let tx = self.writer.tx.get_or_init(|| spawn_writer(self));
        match tx {
            Some(tx) => {
                if let Err(mpsc::SendError(Msg::Job(job))) = tx.send(Msg::Job(Box::new(job))) {
                    job(self);
                }
            }
            None => job(self),
        }
    }

    /// Block until every write queued so far has been applied. Cheap (no-op)
    /// when nothing was ever queued.
    pub fn flush_writes(&self) {
        let _ = self.flush_writes_with_timeout(FLUSH_TIMEOUT);
    }

    /// Like [`Self::flush_writes`], but with an explicit budget. Returns `false`
    /// if the writer did not acknowledge within `budget` (best-effort; does not
    /// claim zero loss under lock contention).
    pub fn flush_writes_with_timeout(&self, budget: Duration) -> bool {
        let Some(Some(tx)) = self.writer.tx.get() else {
            return true;
        };
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if tx.send(Msg::Flush(ack_tx)).is_ok() {
            ack_rx.recv_timeout(budget).is_ok()
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_writes_are_applied_after_flush() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_dir(dir.path()).unwrap();
        for i in 0..50 {
            db.write_behind(move |d| {
                let _ = d.insert_audit_log(&AuditLog {
                    ts: i,
                    client_tool: "t".into(),
                    ..Default::default()
                });
            });
        }
        db.flush_writes();
        assert_eq!(db.recent_audit_logs(100, None).unwrap().len(), 50);
    }

    #[test]
    fn a_panicking_job_does_not_kill_the_writer() {
        let db = Database::open_memory().unwrap();
        db.write_behind(|_| panic!("boom"));
        db.write_behind(|d| {
            let _ = d.insert_audit_log(&AuditLog::default());
        });
        db.flush_writes();
        assert_eq!(db.recent_audit_logs(10, None).unwrap().len(), 1);
    }

    #[test]
    fn memory_db_writes_are_visible_after_flush() {
        let db = Database::open_memory().unwrap();
        db.write_behind(|d| {
            let _ = d.insert_audit_log(&AuditLog::default());
        });
        db.flush_writes();
        assert_eq!(db.recent_audit_logs(10, None).unwrap().len(), 1);
    }
}
