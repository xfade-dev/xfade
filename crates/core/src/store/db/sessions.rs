use super::*;

impl Database {
    /// Find the most recent session whose conversation-opener fingerprint
    /// matches and that started at/after `cutoff_ts` (RFC3339). Consecutive
    /// turns of one conversation reuse the session id this way.
    pub fn find_recent_session_id(
        &self,
        fingerprint: &str,
        cutoff_ts: &str,
    ) -> Result<Option<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id FROM sessions WHERE fingerprint = ?1 AND started_at >= ?2
             ORDER BY started_at DESC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![fingerprint, cutoff_ts])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    /// Insert a new session row, evicting sessions past the retention window
    /// (and beyond the row cap) — new-session inserts are once per
    /// conversation, so the cleanup cost is amortized there.
    pub fn insert_session(
        &self,
        id: &str,
        fingerprint: &str,
        started_at: &str,
        first_prompt: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO sessions (id, fingerprint, started_at, first_prompt)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, fingerprint, started_at, first_prompt],
        )?;
        let retention_cutoff = (OffsetDateTime::now_utc()
            - time::Duration::days(SESSION_RETENTION_DAYS))
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
        conn.execute(
            "DELETE FROM sessions WHERE started_at < ?1",
            params![retention_cutoff],
        )?;
        conn.execute(
            "DELETE FROM sessions WHERE id IN (
                SELECT id FROM sessions ORDER BY started_at DESC, id DESC
                LIMIT -1 OFFSET ?1
            )",
            params![MAX_SESSION_ROWS],
        )?;
        Ok(())
    }

    /// Fold one request's outcome into its session: accumulate tokens, refresh
    /// provider/model/tool (first writer wins for empty fields), set status
    /// and ended_at. Best-effort caller — errors are the caller's choice.
    #[allow(clippy::too_many_arguments)] // one flat record per logging site
    pub fn update_session_progress(
        &self,
        session_id: &str,
        tool: &str,
        provider_id: &str,
        model: Option<&str>,
        prompt_tokens: i64,
        completion_tokens: i64,
        cost_usd_micros: i64,
        status: &str,
        ended_at: &str,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE sessions SET
                tool = CASE WHEN ?2 != '' THEN ?2 ELSE tool END,
                provider_id = CASE WHEN ?3 != '' THEN ?3 ELSE provider_id END,
                model = COALESCE(?4, model),
                prompt_tokens = prompt_tokens + ?5,
                completion_tokens = completion_tokens + ?6,
                cost_usd_micros = cost_usd_micros + ?7,
                status = ?8,
                ended_at = ?9
             WHERE id = ?1",
            params![
                session_id,
                tool,
                provider_id,
                model,
                prompt_tokens,
                completion_tokens,
                cost_usd_micros,
                status,
                ended_at
            ],
        )?;
        Ok(())
    }

    /// Record a model/route switch on the session timeline. `session_id` is
    /// NULL at switch time (config-level switches have no request context);
    /// the forward pipeline backfills it from the next matching request.
    pub fn insert_handover(
        &self,
        tool: &str,
        from_model: Option<&str>,
        to_model: Option<&str>,
        ts: &str,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT INTO handovers (tool, session_id, from_model, to_model, ts, injected, injected_at)
             VALUES (?1, NULL, ?2, ?3, ?4, 0, NULL)",
            params![tool, from_model, to_model, ts],
        )?;
        Ok(())
    }

    /// Attach `session_id` to the most recent not-yet-attributed handover
    /// within the time window (RFC3339 `cutoff_ts`).
    pub fn backfill_handover_session(&self, session_id: &str, cutoff_ts: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE handovers SET session_id = ?1
             WHERE session_id IS NULL AND ts >= ?2
               AND id = (SELECT id FROM handovers
                         WHERE session_id IS NULL AND ts >= ?2
                         ORDER BY id DESC LIMIT 1)",
            params![session_id, cutoff_ts],
        )?;
        Ok(())
    }

    /// List sessions, newest first.
    pub fn list_sessions(&self, limit: usize) -> Result<Vec<SessionRow>> {
        self.flush_writes();
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, tool, provider_id, model, started_at, ended_at, status,
                    prompt_tokens, completion_tokens, cost_usd_micros, first_prompt
             FROM sessions ORDER BY started_at DESC LIMIT ?1",
        )?;
        let mut rows = stmt.query(params![limit as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(SessionRow {
                id: row.get(0)?,
                tool: row.get(1)?,
                provider_id: row.get(2)?,
                model: row.get(3)?,
                started_at: row.get(4)?,
                ended_at: row.get(5)?,
                status: row.get(6)?,
                prompt_tokens: row.get(7)?,
                completion_tokens: row.get(8)?,
                cost_usd_micros: row.get(9)?,
                first_prompt: row.get(10)?,
            });
        }
        Ok(out)
    }

    /// Fetch one session by id.
    pub fn get_session(&self, id: &str) -> Result<Option<SessionRow>> {
        self.flush_writes();
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, tool, provider_id, model, started_at, ended_at, status,
                    prompt_tokens, completion_tokens, cost_usd_micros, first_prompt
             FROM sessions WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        match rows.next()? {
            Some(row) => Ok(Some(SessionRow {
                id: row.get(0)?,
                tool: row.get(1)?,
                provider_id: row.get(2)?,
                model: row.get(3)?,
                started_at: row.get(4)?,
                ended_at: row.get(5)?,
                status: row.get(6)?,
                prompt_tokens: row.get(7)?,
                completion_tokens: row.get(8)?,
                cost_usd_micros: row.get(9)?,
                first_prompt: row.get(10)?,
            })),
            None => Ok(None),
        }
    }

    /// Handovers attributed to one session, oldest first.
    pub fn list_handovers(&self, session_id: &str) -> Result<Vec<HandoverRow>> {
        self.flush_writes();
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, tool, session_id, from_model, to_model, ts, injected, injected_at
             FROM handovers WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let mut rows = stmt.query(params![session_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(HandoverRow {
                id: row.get(0)?,
                tool: row.get(1)?,
                session_id: row.get(2)?,
                from_model: row.get(3)?,
                to_model: row.get(4)?,
                ts: row.get(5)?,
                injected: row.get::<_, i64>(6)? != 0,
                injected_at: row.get(7)?,
            });
        }
        Ok(out)
    }

    /// Find the most recent pending handover that has not been injected yet.
    /// Prefers a handover already attributed to `session_id`; falls back to the
    /// newest unattributed row (`session_id IS NULL`) within `cutoff_ts`.
    /// Returns `None` when no session id is available — auto-inject must not
    /// claim a pending handover for an unidentified conversation.
    pub fn find_pending_handover(
        &self,
        session_id: Option<&str>,
        cutoff_ts: &str,
    ) -> Result<Option<HandoverRow>> {
        let Some(sid) = session_id else {
            return Ok(None);
        };
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, tool, session_id, from_model, to_model, ts, injected, injected_at
             FROM handovers
             WHERE (session_id = ?1 OR session_id IS NULL)
               AND ts >= ?2
               AND injected = 0
             ORDER BY CASE WHEN session_id = ?1 THEN 0 ELSE 1 END, id DESC
             LIMIT 1",
        )?;
        let mut rows = stmt.query(params![sid, cutoff_ts])?;
        match rows.next()? {
            Some(row) => Ok(Some(HandoverRow {
                id: row.get(0)?,
                tool: row.get(1)?,
                session_id: row.get(2)?,
                from_model: row.get(3)?,
                to_model: row.get(4)?,
                ts: row.get(5)?,
                injected: row.get::<_, i64>(6)? != 0,
                injected_at: row.get(7)?,
            })),
            None => Ok(None),
        }
    }

    /// Mark a handover as injected, attributing it to `session_id` if currently NULL.
    pub fn mark_handover_injected(
        &self,
        id: i64,
        session_id: &str,
        injected_at: &str,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE handovers
             SET injected = 1,
                 injected_at = ?1,
                 session_id = CASE WHEN (session_id IS NULL OR session_id = '') AND ?2 != '' THEN ?2 ELSE session_id END
             WHERE id = ?3",
            params![injected_at, session_id, id],
        )?;
        Ok(())
    }

    // ── Circuit breaker persistence ───────────────────────────────────────
}
