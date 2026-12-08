use super::*;

impl Database {
    /// List recently unmatched models from `request_logs` within the last `days`.
    pub fn list_recent_unmatched_models(&self, days: u32) -> Result<Vec<UnmatchedModelSummary>> {
        self.flush_writes();
        let cutoff = (OffsetDateTime::now_utc() - time::Duration::days(days as i64))
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT model, COUNT(*) AS cnt
             FROM request_logs
             WHERE route_match_status = 'unmatched'
               AND model IS NOT NULL
               AND model != ''
               AND ts >= ?1
             GROUP BY model
             ORDER BY cnt DESC, model ASC",
        )?;
        let mut rows = stmt.query(params![cutoff])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(UnmatchedModelSummary {
                model: row.get(0)?,
                count: row.get::<_, i64>(1)? as u64,
            });
        }
        Ok(out)
    }

    /// List recently observed 2xx models per `provider_id` within the last `days`,
    /// ordered by successful request count descending.
    pub fn list_successful_provider_models(
        &self,
        days: u32,
    ) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
        self.flush_writes();
        let cutoff = (OffsetDateTime::now_utc() - time::Duration::days(days as i64))
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT provider_id, model, COUNT(*) AS cnt
             FROM request_logs
             WHERE status >= 200
               AND status < 300
               AND provider_id IS NOT NULL
               AND provider_id != ''
               AND model IS NOT NULL
               AND model != ''
               AND ts >= ?1
             GROUP BY provider_id, model
             ORDER BY provider_id ASC, cnt DESC, model ASC",
        )?;
        let mut rows = stmt.query(params![cutoff])?;
        let mut out: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        while let Some(row) = rows.next()? {
            let pid: String = row.get(0)?;
            let model: String = row.get(1)?;
            out.entry(pid).or_default().push(model);
        }
        Ok(out)
    }

    pub fn insert_request_log(&self, log: &RequestLog) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO request_logs (ts, endpoint, model, provider_id, tool, status, prompt_tokens, completion_tokens, cached_prompt_tokens, cache_write_tokens, duration_ms, error, session_id, cost_usd_micros, route_match_status, matched_tier, match_layer)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                log.ts,
                log.endpoint,
                log.model,
                log.provider_id,
                log.tool,
                log.status,
                log.prompt_tokens,
                log.completion_tokens,
                log.cached_prompt_tokens,
                log.cache_write_tokens,
                log.duration_ms,
                log.error,
                log.session_id,
                log.cost_usd_micros,
                log.route_match_status.as_deref().unwrap_or("matched"),
                log.matched_tier,
                log.match_layer,
            ],
        )?;
        // Eviction: retain the most recent MAX_REQUEST_LOG_ROWS rows, deleting the oldest once exceeded.
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM request_logs", [], |row| row.get(0))?;
        if count > MAX_REQUEST_LOG_ROWS as i64 {
            let excess = count - MAX_REQUEST_LOG_ROWS as i64;
            conn.execute(
                "DELETE FROM request_logs WHERE id IN (
                    SELECT id FROM request_logs ORDER BY id ASC LIMIT ?1
                )",
                params![excess],
            )?;
        }
        Ok(())
    }

    /// Aggregate request stats since `since_ts` (RFC3339). When `tool` is
    /// given, only rows logged for that tool's providers are counted —
    /// provider ids can collide across tools, so scoped views (TUI) must
    /// filter by tool to avoid bleeding another tool's numbers in.
    pub fn stats_since(
        &self,
        since_ts: &str,
        by: StatsGroupBy,
        tool: Option<&ToolKind>,
    ) -> Result<Vec<StatsRow>> {
        self.flush_writes();
        let group_expr = match by {
            StatsGroupBy::Provider => "provider_id",
            StatsGroupBy::Model => "COALESCE(model, '(unknown)')",
            StatsGroupBy::Session => "COALESCE(session_id, '(detached)')",
        };
        let tool_filter = if tool.is_some() { " AND tool = ?2" } else { "" };
        let sql = format!(
            "SELECT {group_expr}, COUNT(*),
                    COALESCE(SUM(prompt_tokens), 0),
                    COALESCE(SUM(completion_tokens), 0),
                    COALESCE(SUM(cached_prompt_tokens), 0),
                    COALESCE(SUM(cache_write_tokens), 0),
                    COALESCE(SUM(cost_usd_micros), 0),
                    SUM(CASE WHEN status >= 400 OR status = 0 THEN 1 ELSE 0 END),
                    CAST(AVG(duration_ms) AS INTEGER)
             FROM request_logs WHERE ts >= ?1{tool_filter}
             GROUP BY {group_expr} ORDER BY 2 DESC"
        );
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = match tool {
            Some(t) => stmt.query(params![since_ts, t.as_str()])?,
            None => stmt.query(params![since_ts])?,
        };
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(StatsRow {
                group: row.get(0)?,
                requests: row.get(1)?,
                prompt_tokens: row.get(2)?,
                completion_tokens: row.get(3)?,
                cached_prompt_tokens: row.get(4)?,
                cache_write_tokens: row.get(5)?,
                cost_usd_micros: row.get(6)?,
                errors: row.get(7)?,
                avg_duration_ms: row.get(8)?,
            });
        }
        Ok(out)
    }

    /// Read the most recent `limit` request logs (reverse insertion order). Used for test assertions.
    pub fn recent_request_logs(&self, limit: usize) -> Result<Vec<RequestLog>> {
        self.flush_writes();
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT ts, endpoint, model, provider_id, tool, status, prompt_tokens, completion_tokens, cached_prompt_tokens, cache_write_tokens, duration_ms, error, session_id, cost_usd_micros, route_match_status, matched_tier, match_layer
             FROM request_logs ORDER BY id DESC LIMIT ?1",
        )?;
        let mut rows = stmt.query(params![limit as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(RequestLog {
                ts: row.get(0)?,
                endpoint: row.get(1)?,
                model: row.get(2)?,
                provider_id: row.get(3)?,
                tool: row.get(4)?,
                status: row.get(5)?,
                prompt_tokens: row.get(6)?,
                completion_tokens: row.get(7)?,
                cached_prompt_tokens: row.get(8)?,
                cache_write_tokens: row.get(9)?,
                duration_ms: row.get(10)?,
                error: row.get(11)?,
                session_id: row.get(12)?,
                cost_usd_micros: row.get(13)?,
                route_match_status: row.get(14)?,
                matched_tier: row.get(15)?,
                match_layer: row.get(16)?,
            });
        }
        Ok(out)
    }

    /// Insert an immutable audit record for an outgoing proxied request.
    pub fn insert_audit_log(&self, log: &AuditLog) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO audit_logs (ts, client_tool, client_token_id, provider_id, upstream_domain, upstream_model, key_ref, status_code, duration_ms, prompt_tokens, completion_tokens, failover_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                log.ts as i64,
                log.client_tool,
                log.client_token_id,
                log.provider_id,
                log.upstream_domain,
                log.upstream_model,
                log.key_ref,
                log.status_code as i64,
                log.duration_ms as i64,
                log.prompt_tokens as i64,
                log.completion_tokens as i64,
                log.failover_path,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Read the most recent `limit` audit logs, optionally filtered by `tool`.
    pub fn recent_audit_logs(&self, limit: usize, tool: Option<&str>) -> Result<Vec<AuditLog>> {
        self.flush_writes();
        let conn = self.conn();
        let (sql, param) = match tool {
            Some(t) => (
                "SELECT id, ts, client_tool, client_token_id, provider_id, upstream_domain, upstream_model, key_ref, status_code, duration_ms, prompt_tokens, completion_tokens, failover_path
                 FROM audit_logs WHERE client_tool = ?1 ORDER BY id DESC LIMIT ?2",
                Some(t.to_string()),
            ),
            None => (
                "SELECT id, ts, client_tool, client_token_id, provider_id, upstream_domain, upstream_model, key_ref, status_code, duration_ms, prompt_tokens, completion_tokens, failover_path
                 FROM audit_logs ORDER BY id DESC LIMIT ?1",
                None,
            ),
        };

        let mut stmt = conn.prepare(sql)?;
        let mut rows = match param {
            Some(t) => stmt.query(params![t, limit as i64])?,
            None => stmt.query(params![limit as i64])?,
        };

        let mut res = Vec::new();
        while let Some(row) = rows.next()? {
            res.push(AuditLog {
                id: row.get(0)?,
                ts: row.get::<_, i64>(1)? as u64,
                client_tool: row.get(2)?,
                client_token_id: row.get(3)?,
                provider_id: row.get(4)?,
                upstream_domain: row.get(5)?,
                upstream_model: row.get(6)?,
                key_ref: row.get(7)?,
                status_code: row.get::<_, i64>(8)? as u16,
                duration_ms: row.get::<_, i64>(9)? as u64,
                prompt_tokens: row.get::<_, i64>(10)? as u64,
                completion_tokens: row.get::<_, i64>(11)? as u64,
                failover_path: row.get(12)?,
            });
        }
        Ok(res)
    }

    /// Export audit logs optionally starting from a timestamp.
    pub fn export_audit_logs(&self, since_ts: Option<u64>) -> Result<Vec<AuditLog>> {
        self.flush_writes();
        let conn = self.conn();
        let sql = match since_ts {
            Some(_) => "SELECT id, ts, client_tool, client_token_id, provider_id, upstream_domain, upstream_model, key_ref, status_code, duration_ms, prompt_tokens, completion_tokens, failover_path
                        FROM audit_logs WHERE ts >= ?1 ORDER BY id ASC",
            None => "SELECT id, ts, client_tool, client_token_id, provider_id, upstream_domain, upstream_model, key_ref, status_code, duration_ms, prompt_tokens, completion_tokens, failover_path
                     FROM audit_logs ORDER BY id ASC",
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = match since_ts {
            Some(ts) => stmt.query(params![ts as i64])?,
            None => stmt.query([])?,
        };
        let mut res = Vec::new();
        while let Some(row) = rows.next()? {
            res.push(AuditLog {
                id: row.get(0)?,
                ts: row.get::<_, i64>(1)? as u64,
                client_tool: row.get(2)?,
                client_token_id: row.get(3)?,
                provider_id: row.get(4)?,
                upstream_domain: row.get(5)?,
                upstream_model: row.get(6)?,
                key_ref: row.get(7)?,
                status_code: row.get::<_, i64>(8)? as u16,
                duration_ms: row.get::<_, i64>(9)? as u64,
                prompt_tokens: row.get::<_, i64>(10)? as u64,
                completion_tokens: row.get::<_, i64>(11)? as u64,
                failover_path: row.get(12)?,
            });
        }
        Ok(res)
    }

    // ── Egress whitelist & policy ─────────────────────────────────────────
}
