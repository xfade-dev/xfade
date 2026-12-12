use crate::dto::ProxyStatus;
use reqwest::Client;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::AppHandle;
use tauri_plugin_shell::ShellExt;
use xfade_core::daemon::{self, DaemonConfig};
use xfade_core::proxy::status::StatusDto;

static STATUS_CLIENT: OnceLock<Client> = OnceLock::new();

fn status_client() -> Option<&'static Client> {
    if let Some(c) = STATUS_CLIENT.get() {
        return Some(c);
    }
    let built = Client::builder()
        .timeout(std::time::Duration::from_millis(500))
        .build()
        .ok()?;
    let _ = STATUS_CLIENT.set(built);
    STATUS_CLIENT.get()
}

fn probe_host(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed == "0.0.0.0" {
        return "127.0.0.1".to_string();
    }
    if trimmed == "::" {
        return "[::1]".to_string();
    }
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        return format!("[{trimmed}]");
    }
    trimmed.to_string()
}

fn resolve_data_dir() -> Option<PathBuf> {
    xfade_core::paths::AppPaths::try_from_env()
        .ok()
        .map(|p| p.data_dir)
}

fn stopped() -> ProxyStatus {
    ProxyStatus {
        running: false,
        managed: false,
        port: None,
        host: None,
        auth_enabled: false,
        auth_error: false,
        circuits: vec![],
    }
}

#[cfg(test)]
pub fn unmanaged_status(
    host: &str,
    port: u16,
    auth_enabled: bool,
    circuits: Vec<xfade_core::proxy::status::CircuitDto>,
) -> ProxyStatus {
    ProxyStatus {
        running: true,
        managed: false,
        port: Some(port),
        host: Some(host.to_string()),
        auth_enabled,
        auth_error: false,
        circuits,
    }
}

/// Read the daemon.json config from `dd` (falling back to the `auth_token` file
/// when `cfg.auth_token` is absent); returns None if not installed.
pub fn config_in_dir(dd: &Path) -> Option<DaemonConfig> {
    let mut cfg = daemon::read(dd)?;
    if cfg.auth_token.as_deref().map_or(true, |t| t.is_empty()) {
        cfg.auth_token = std::fs::read_to_string(daemon::token_file_path(dd))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    Some(cfg)
}

/// Read the daemon.json config (and fall back to the `auth_token` file when
/// `cfg.auth_token` is absent); returns None if not installed.
pub fn config() -> Option<DaemonConfig> {
    config_in_dir(&resolve_data_dir()?)
}

/// Query /__xfade/status. Returns stopped on connection/auth failure.
#[cfg(test)]
pub async fn status(host: &str, port: u16, auth_token: Option<&str>) -> ProxyStatus {
    status_with_managed(host, port, auth_token, true).await
}

async fn status_with_managed(
    host: &str,
    port: u16,
    auth_token: Option<&str>,
    managed: bool,
) -> ProxyStatus {
    let url = format!("http://{}:{port}/__xfade/status", probe_host(host));
    let Some(client) = status_client() else {
        return stopped();
    };
    let mut req = client.get(&url);
    if let Some(t) = auth_token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    match req.send().await {
        Ok(r) if r.status().is_success() => match r.json::<StatusDto>().await {
            Ok(s) => ProxyStatus {
                running: s.running,
                managed,
                port: Some(s.port),
                host: Some(s.host),
                auth_enabled: s.auth_enabled,
                auth_error: false,
                circuits: s.circuits,
            },
            Err(_) => stopped(),
        },
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => ProxyStatus {
            running: true,
            managed,
            port: Some(port),
            host: Some(host.to_string()),
            auth_enabled: true,
            auth_error: true,
            circuits: vec![],
        },
        _ => stopped(),
    }
}

/// Query status per the daemon.json config; falls back to probing 127.0.0.1:24860
/// (reported as `managed: false`) when `daemon.json` is absent.
pub async fn status_from_config() -> ProxyStatus {
    let cfg = tokio::task::spawn_blocking(config).await.ok().flatten();
    match cfg {
        Some(cfg) => {
            status_with_managed(&cfg.host, cfg.port, cfg.auth_token.as_deref(), true).await
        }
        None => {
            let fallback = status_with_managed("127.0.0.1", 24860, None, false).await;
            if fallback.running {
                fallback
            } else {
                stopped()
            }
        }
    }
}

/// Args for `xfade serve install` (host/port/auth_token).
pub fn install_args(host: &str, port: u16, auth_token: Option<String>) -> Vec<String> {
    let mut v = vec![
        "serve".into(),
        "install".into(),
        "--host".into(),
        host.into(),
        "--port".into(),
        port.to_string(),
    ];
    if let Some(t) = auth_token {
        v.push("--auth-token".into());
        v.push(t);
    }
    v
}

/// Args for `xfade serve uninstall`.
#[cfg(test)]
pub fn uninstall_args() -> Vec<String> {
    vec!["serve".into(), "uninstall".into()]
}

fn format_sidecar_error(code: Option<i32>, stderr: &[u8], stdout: &[u8]) -> String {
    let err_text = String::from_utf8_lossy(stderr).trim().to_string();
    let detail = if !err_text.is_empty() {
        err_text
    } else {
        String::from_utf8_lossy(stdout).trim().to_string()
    };
    if detail.is_empty() {
        format!("xfade serve install failed (exit {code:?})")
    } else {
        format!("xfade serve install failed (exit {code:?}): {detail}")
    }
}

/// Wait until the daemon's listening port is released, up to `timeout`.
///
/// Probes by *binding* the port: binding succeeds only when nothing else holds
/// it, which is what "released" means. A `connect`-based probe (the previous
/// implementation) is unreliable on Windows, where connecting to a listening
/// socket whose accept backlog has not drained can time out and be mistaken for
/// "released".
pub async fn wait_for_port_release(
    host: &str,
    port: u16,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let probe = format!("{}:{port}", probe_host(host));
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if tokio::net::TcpListener::bind(&probe).await.is_ok() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for {probe} to be released after stopping daemon"
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Start the daemon: run `xfade serve install` via the sidecar (writes the plist + launchctl load).
/// install is idempotent (unload-then-load inside the CLI), so it can be called repeatedly. The
/// sidecar's current_exe points at the in-app xfade, so the plist reference is correct.
pub async fn start(
    app: &AppHandle,
    host: String,
    port: u16,
    auth_token: Option<String>,
) -> Result<(), String> {
    let args = install_args(&host, port, auth_token);
    let output = app
        .shell()
        .sidecar("xfade")
        .map_err(|e| e.to_string())?
        .args(&args)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format_sidecar_error(
            output.status.code(),
            &output.stderr,
            &output.stdout,
        ))
    }
}

/// Stop the daemon without deleting `daemon.json`, preserving host/port/auth_token.
pub fn stop_in_home(home: &Path) -> Result<(), String> {
    daemon::unload_job(home).map_err(|e| e.to_string())
}

/// Stop the daemon without uninstalling `daemon.json`.
pub async fn stop() -> Result<(), String> {
    let home = xfade_core::paths::AppPaths::try_from_env()
        .map_err(|e| e.to_string())?
        .home_dir;
    tokio::task::spawn_blocking(move || stop_in_home(&home))
        .await
        .map_err(|e| e.to_string())?
}

/// Restart the managed daemon with the current `daemon.json` config (or defaults).
/// Propagates stop errors and waits for the listening port to close before starting.
pub async fn restart(app: &AppHandle) -> Result<(), String> {
    let cfg = tokio::task::spawn_blocking(config).await.ok().flatten();
    let (host, port, auth_token) = cfg
        .map(|c| (c.host, c.port, c.auth_token))
        .unwrap_or_else(|| ("127.0.0.1".into(), 24860, None));
    stop().await?;
    wait_for_port_release(&host, port, std::time::Duration::from_secs(3)).await?;
    start(app, host, port, auth_token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use xfade_core::proxy::ProxyService;
    use xfade_core::store::secrets::MockStore;
    use xfade_core::Core;

    #[tokio::test]
    async fn status_queries_running_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            ProxyService::new(core)
                .with_host_port("127.0.0.1", port)
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let s = status("127.0.0.1", port, None).await;
        assert!(s.running);
        assert_eq!(s.port, Some(port));
        tx.send(()).unwrap();
        h.await.unwrap().unwrap();
    }

    #[test]
    fn config_reads_daemon_json() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dd = daemon::data_dir(&home);
        daemon::write(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: Some("t".into()),
            },
        )
        .unwrap();
        let cfg = config_in_dir(&dd).expect("config should read");
        assert_eq!(cfg.port, 24860);
        assert_eq!(cfg.auth_token.as_deref(), Some("t"));
    }

    #[test]
    fn install_args_shape() {
        let with_tok = install_args("127.0.0.1", 24860, Some("t".into()));
        assert_eq!(
            with_tok,
            vec![
                "serve",
                "install",
                "--host",
                "127.0.0.1",
                "--port",
                "24860",
                "--auth-token",
                "t"
            ]
        );
        let no_tok = install_args("127.0.0.1", 9000, None);
        assert_eq!(
            no_tok,
            vec!["serve", "install", "--host", "127.0.0.1", "--port", "9000"]
        );
    }

    #[test]
    fn uninstall_args_shape() {
        assert_eq!(uninstall_args(), vec!["serve", "uninstall"]);
    }

    #[test]
    fn proxy_status_unmanaged_fallback_sets_managed_false() {
        let s = unmanaged_status("127.0.0.1", 24860, false, vec![]);
        assert!(s.running);
        assert!(!s.managed);
        assert_eq!(s.port, Some(24860));
        assert_eq!(s.host.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn stop_in_dir_preserves_daemon_json() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dd = daemon::data_dir(&home);
        daemon::write(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: Some("tok".into()),
            },
        )
        .unwrap();
        stop_in_home(&home).unwrap();
        assert!(daemon::read(&dd).is_some());
    }

    #[tokio::test]
    async fn status_distinguishes_401_auth_mismatch_from_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            ProxyService::new(core)
                .with_host_port("127.0.0.1", port)
                .with_auth_token(Some("expected-secret".into()))
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let wrong = status("127.0.0.1", port, Some("wrong-secret")).await;
        assert!(wrong.running, "401 must report running=true, not stopped");
        assert!(wrong.auth_error, "401 must set auth_error=true");
        assert!(wrong.auth_enabled);
        assert_eq!(wrong.port, Some(port));

        let missing = status("127.0.0.1", port, None).await;
        assert!(missing.running);
        assert!(missing.auth_error);

        let ok = status("127.0.0.1", port, Some("expected-secret")).await;
        assert!(ok.running);
        assert!(!ok.auth_error);
        assert!(ok.auth_enabled);

        tx.send(()).unwrap();
        h.await.unwrap().unwrap();
    }

    #[test]
    fn format_sidecar_error_prefers_stderr_then_stdout() {
        assert_eq!(
            format_sidecar_error(Some(1), b"permission denied\n", b"ignored"),
            "xfade serve install failed (exit Some(1)): permission denied"
        );
        assert_eq!(
            format_sidecar_error(Some(2), b"   \n", b"stdout details\n"),
            "xfade serve install failed (exit Some(2)): stdout details"
        );
        assert_eq!(
            format_sidecar_error(None, b"", b""),
            "xfade serve install failed (exit None)"
        );
    }

    #[tokio::test]
    async fn wait_for_port_release_succeeds_after_drop_and_errors_when_held() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // Still bound -> times out
        let err = wait_for_port_release("127.0.0.1", port, std::time::Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.contains("timed out waiting"));

        // Drop listener asynchronously -> succeeds once released
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            drop(listener);
        });
        wait_for_port_release("127.0.0.1", port, std::time::Duration::from_secs(2))
            .await
            .unwrap();
        handle.await.unwrap();
    }
}
