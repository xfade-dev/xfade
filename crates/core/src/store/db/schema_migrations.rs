use super::*;

fn table_columns(conn: &Connection, table: &str) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    let mut cols = std::collections::HashSet::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        cols.insert(name);
    }
    Ok(cols)
}

fn ensure_column(
    conn: &Connection,
    cols: &std::collections::HashSet<String>,
    col: &str,
    alter_sql: &str,
) -> Result<()> {
    if !cols.contains(col) {
        conn.execute(alter_sql, [])?;
    }
    Ok(())
}

impl Database {
    pub(super) fn migrate(&self) -> Result<()> {
        let mut conn = self.conn();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS providers (
                tool TEXT NOT NULL,
                id TEXT NOT NULL,
                base_url TEXT,
                key_ref TEXT NOT NULL,
                protocol TEXT NOT NULL DEFAULT 'chat',
                extra TEXT NOT NULL DEFAULT 'null',
                is_active INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (tool, id)
            );
            CREATE TABLE IF NOT EXISTS proxy_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                routes TEXT NOT NULL,
                model_override TEXT,
                target_protocol TEXT NOT NULL DEFAULT 'chat',
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS request_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL, endpoint TEXT NOT NULL, model TEXT,
                provider_id TEXT NOT NULL, status INTEGER NOT NULL,
                prompt_tokens INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                cached_prompt_tokens INTEGER NOT NULL DEFAULT 0,
                cache_write_tokens INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL, error TEXT,
                tool TEXT NOT NULL DEFAULT '',
                session_id TEXT,
                cost_usd_micros INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_request_logs_ts ON request_logs(ts);
            CREATE TABLE IF NOT EXISTS circuit_state (
                provider_id TEXT PRIMARY KEY,
                fails INTEGER NOT NULL DEFAULT 0,
                cooldown_until_secs INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                tool TEXT NOT NULL DEFAULT '',
                fingerprint TEXT NOT NULL,
                provider_id TEXT,
                model TEXT,
                started_at TEXT NOT NULL,
                ended_at TEXT,
                status TEXT NOT NULL DEFAULT 'running',
                prompt_tokens INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                cost_usd_micros INTEGER NOT NULL DEFAULT 0,
                first_prompt TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_fingerprint
                ON sessions(fingerprint, started_at);
            CREATE INDEX IF NOT EXISTS idx_sessions_started ON sessions(started_at);
            CREATE TABLE IF NOT EXISTS handovers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tool TEXT NOT NULL DEFAULT '',
                session_id TEXT,
                from_model TEXT,
                to_model TEXT,
                ts TEXT NOT NULL,
                injected INTEGER NOT NULL DEFAULT 0,
                injected_at TEXT
            );
            CREATE TABLE IF NOT EXISTS client_tokens (
                tool TEXT PRIMARY KEY,
                token TEXT NOT NULL,
                created_at_secs INTEGER NOT NULL,
                last_used_secs INTEGER
            );
            CREATE TABLE IF NOT EXISTS profile_tokens (
                token TEXT PRIMARY KEY,
                tool TEXT NOT NULL,
                profile TEXT NOT NULL,
                created_at_secs INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_profile_tokens_profile
                ON profile_tokens (profile);
            CREATE TABLE IF NOT EXISTS tool_routes (
                tool TEXT PRIMARY KEY,
                routes TEXT NOT NULL,
                model_override TEXT,
                target_protocol TEXT NOT NULL DEFAULT 'chat',
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                client_tool TEXT NOT NULL,
                client_token_id TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                upstream_domain TEXT NOT NULL,
                upstream_model TEXT NOT NULL,
                key_ref TEXT NOT NULL,
                status_code INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                prompt_tokens INTEGER DEFAULT 0,
                completion_tokens INTEGER DEFAULT 0,
                failover_path TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_audit_logs_ts ON audit_logs(ts);
            CREATE TABLE IF NOT EXISTS egress_whitelist (
                domain TEXT PRIMARY KEY,
                created_at_secs INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS egress_policy (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                policy TEXT NOT NULL DEFAULT 'registered'
            );
            INSERT OR IGNORE INTO egress_policy (id, policy) VALUES (1, 'registered');
            CREATE TABLE IF NOT EXISTS model_mappings (
                client_model TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                upstream_model TEXT NOT NULL,
                PRIMARY KEY (client_model, provider_id)
            );
            CREATE TABLE IF NOT EXISTS model_map_profiles (
                name TEXT PRIMARY KEY,
                description TEXT NOT NULL DEFAULT '',
                mappings_json TEXT NOT NULL,
                bundle_json TEXT,
                is_active INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS model_pricing (
                model_pattern TEXT NOT NULL,
                input_micros_per_m INTEGER NOT NULL,
                output_micros_per_m INTEGER NOT NULL,
                cache_read_micros_per_m INTEGER NOT NULL DEFAULT 0,
                cache_write_micros_per_m INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (model_pattern, source)
            );
            CREATE INDEX IF NOT EXISTS idx_model_pricing_source ON model_pricing(source);",
        )?;
        // Idempotent column migration for pre-v0.3 databases where proxy_state
        // existed without model_override / target_protocol.
        let existing_cols = table_columns(&conn, "proxy_state")?;
        for (col, sql) in [
            (
                "model_override",
                "ALTER TABLE proxy_state ADD COLUMN model_override TEXT",
            ),
            (
                "target_protocol",
                "ALTER TABLE proxy_state ADD COLUMN target_protocol TEXT NOT NULL DEFAULT 'chat'",
            ),
            (
                "smart_enabled",
                "ALTER TABLE proxy_state ADD COLUMN smart_enabled INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "route_models",
                "ALTER TABLE proxy_state ADD COLUMN route_models TEXT",
            ),
            (
                "failover_4xx",
                "ALTER TABLE proxy_state ADD COLUMN failover_4xx INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "models_merge",
                "ALTER TABLE proxy_state ADD COLUMN models_merge INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "model_routes",
                "ALTER TABLE proxy_state ADD COLUMN model_routes TEXT",
            ),
            (
                "handover_auto_inject",
                "ALTER TABLE proxy_state ADD COLUMN handover_auto_inject INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "routing_v2_exec",
                "ALTER TABLE proxy_state ADD COLUMN routing_v2_exec INTEGER NOT NULL DEFAULT 1",
            ),
        ] {
            ensure_column(&conn, &existing_cols, col, sql)?;
        }

        // Same pattern for request_logs: pre-tool-column databases get a
        // default of '' (those rows only show up in unfiltered stats views).
        let log_cols = table_columns(&conn, "request_logs")?;
        for (col, sql) in [
            (
                "tool",
                "ALTER TABLE request_logs ADD COLUMN tool TEXT NOT NULL DEFAULT ''",
            ),
            (
                "session_id",
                "ALTER TABLE request_logs ADD COLUMN session_id TEXT",
            ),
            (
                "cost_usd_micros",
                "ALTER TABLE request_logs ADD COLUMN cost_usd_micros INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "cached_prompt_tokens",
                "ALTER TABLE request_logs ADD COLUMN cached_prompt_tokens INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "cache_write_tokens",
                "ALTER TABLE request_logs ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "route_match_status",
                "ALTER TABLE request_logs ADD COLUMN route_match_status TEXT DEFAULT 'matched'",
            ),
            (
                "matched_tier",
                "ALTER TABLE request_logs ADD COLUMN matched_tier TEXT",
            ),
            (
                "match_layer",
                "ALTER TABLE request_logs ADD COLUMN match_layer TEXT",
            ),
        ] {
            ensure_column(&conn, &log_cols, col, sql)?;
        }

        let session_cols = table_columns(&conn, "sessions")?;
        ensure_column(
            &conn,
            &session_cols,
            "cost_usd_micros",
            "ALTER TABLE sessions ADD COLUMN cost_usd_micros INTEGER NOT NULL DEFAULT 0",
        )?;

        let existing_handover_cols = table_columns(&conn, "handovers")?;
        ensure_column(
            &conn,
            &existing_handover_cols,
            "injected",
            "ALTER TABLE handovers ADD COLUMN injected INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            &conn,
            &existing_handover_cols,
            "injected_at",
            "ALTER TABLE handovers ADD COLUMN injected_at TEXT",
        )?;

        let provider_cols = table_columns(&conn, "providers")?;
        if !provider_cols.contains("protocol") {
            conn.execute(
                "ALTER TABLE providers ADD COLUMN protocol TEXT NOT NULL DEFAULT 'chat'",
                [],
            )?;
            conn.execute(
                "UPDATE providers SET protocol = 'messages' 
                 WHERE (tool = 'claude' AND base_url IS NULL) 
                    OR base_url LIKE '%anthropic.com%'",
                [],
            )?;
        }
        conn.execute(
            "CREATE TABLE IF NOT EXISTS repo_maps (
                root_path TEXT PRIMARY KEY,
                fingerprint TEXT NOT NULL,
                map_json TEXT NOT NULL,
                generated_at TEXT NOT NULL
            );",
            [],
        )?;
        // Idempotent migration for model_pricing: ensure compound primary key (model_pattern, source)
        let has_compound_pk: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(model_pricing)")?;
            let mut rows = stmt.query([])?;
            let mut pk_count = 0;
            while let Some(row) = rows.next()? {
                let pk: i64 = row.get(5)?;
                if pk > 0 {
                    pk_count += 1;
                }
            }
            pk_count >= 2
        };
        if !has_compound_pk {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS model_pricing_v2 (
                    model_pattern TEXT NOT NULL,
                    input_micros_per_m INTEGER NOT NULL,
                    output_micros_per_m INTEGER NOT NULL,
                    cache_read_micros_per_m INTEGER NOT NULL DEFAULT 0,
                    cache_write_micros_per_m INTEGER NOT NULL DEFAULT 0,
                    source TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY (model_pattern, source)
                );
                INSERT OR IGNORE INTO model_pricing_v2 SELECT * FROM model_pricing;
                DROP TABLE model_pricing;
                ALTER TABLE model_pricing_v2 RENAME TO model_pricing;
                CREATE INDEX IF NOT EXISTS idx_model_pricing_source ON model_pricing(source);",
            )?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tier_routes (
                tool           TEXT NOT NULL,
                tier           TEXT NOT NULL,
                provider_id    TEXT NOT NULL,
                upstream_model TEXT NOT NULL,
                priority       INTEGER,
                weight         INTEGER,
                source         TEXT NOT NULL,
                updated_at     INTEGER NOT NULL,
                PRIMARY KEY (tool, tier, provider_id)
            );
            CREATE INDEX IF NOT EXISTS idx_tier_routes_tool_tier
                ON tier_routes (tool, tier);

            CREATE TABLE IF NOT EXISTS model_overrides (
                tool           TEXT NOT NULL,
                client_model   TEXT NOT NULL,
                provider_id    TEXT NOT NULL,
                upstream_model TEXT NOT NULL,
                priority       INTEGER,
                source         TEXT NOT NULL DEFAULT 'manual',
                updated_at     INTEGER NOT NULL,
                PRIMARY KEY (tool, client_model, provider_id)
            );
            CREATE INDEX IF NOT EXISTS idx_model_overrides_tool_model
                ON model_overrides (tool, client_model);

            CREATE TABLE IF NOT EXISTS provider_catalog (
                tool              TEXT NOT NULL,
                provider_id       TEXT NOT NULL,
                base_url          TEXT NOT NULL,
                protocol          TEXT NOT NULL,
                model_id          TEXT NOT NULL,
                context_window    INTEGER,
                max_output_tokens INTEGER,
                capabilities      TEXT,
                fetched_at        INTEGER NOT NULL,
                PRIMARY KEY (tool, provider_id, base_url, protocol, model_id)
            );
            CREATE INDEX IF NOT EXISTS idx_provider_catalog_provider
                ON provider_catalog (provider_id, fetched_at);

            CREATE TABLE IF NOT EXISTS route_snapshots (
                id         TEXT PRIMARY KEY,
                kind       TEXT NOT NULL,
                tool       TEXT NOT NULL,
                name       TEXT NOT NULL,
                plan_json  TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_route_snapshots_tool_kind
                ON route_snapshots (tool, kind, created_at DESC);

            CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY,
                applied_at TEXT NOT NULL
            );",
        )?;
        let catalog_cols = table_columns(&conn, "provider_catalog")?;
        ensure_column(
            &conn,
            &catalog_cols,
            "max_output_tokens",
            "ALTER TABLE provider_catalog ADD COLUMN max_output_tokens INTEGER",
        )?;
        let profile_cols = table_columns(&conn, "model_map_profiles")?;
        ensure_column(
            &conn,
            &profile_cols,
            "bundle_json",
            "ALTER TABLE model_map_profiles ADD COLUMN bundle_json TEXT",
        )?;
        if !catalog_cols.contains("tool") {
            let tx = conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE provider_catalog_scoped (
                    tool TEXT NOT NULL,
                    provider_id TEXT NOT NULL,
                    base_url TEXT NOT NULL,
                    protocol TEXT NOT NULL,
                    model_id TEXT NOT NULL,
                    context_window INTEGER,
                    max_output_tokens INTEGER,
                    capabilities TEXT,
                    fetched_at INTEGER NOT NULL,
                    PRIMARY KEY (tool, provider_id, base_url, protocol, model_id)
                );
                INSERT INTO provider_catalog_scoped
                    SELECT '', provider_id, '', '', model_id, context_window,
                           max_output_tokens, capabilities, fetched_at
                    FROM provider_catalog;
                DROP TABLE provider_catalog;
                ALTER TABLE provider_catalog_scoped RENAME TO provider_catalog;
                CREATE INDEX idx_provider_catalog_provider
                    ON provider_catalog (provider_id, fetched_at);",
            )?;
            tx.commit()?;
        }
        drop(conn);
        self.migrate_tier_routing_v2()?;
        self.migrate_canonical_tool_ids()?;
        self.migrate_backfill_request_costs()?;
        Ok(())
    }

    fn migrate_tier_routing_v2(&self) -> Result<()> {
        let mut conn = self.conn();
        let already: bool = conn
            .query_row(
                "SELECT 1 FROM schema_migrations WHERE version = 2",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if already {
            return Ok(());
        }

        let now_secs = OffsetDateTime::now_utc().unix_timestamp();
        let now_rfc3339 = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        let legacy_mappings: Vec<(String, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT client_model, provider_id, upstream_model
                 FROM model_mappings
                 ORDER BY client_model, provider_id",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((row.get(0)?, row.get(1)?, row.get(2)?));
            }
            out
        };

        let legacy_profiles: Vec<(String, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT name, description, mappings_json
                 FROM model_map_profiles
                 ORDER BY name",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((row.get(0)?, row.get(1)?, row.get(2)?));
            }
            out
        };

        let tx = conn.transaction()?;

        let backup_json = serde_json::json!({
            "legacy_mappings": legacy_mappings,
            "legacy_profiles_count": legacy_profiles.len(),
        })
        .to_string();
        tx.execute(
            "INSERT OR IGNORE INTO route_snapshots (id, kind, tool, name, plan_json, created_at)
             VALUES ('pre-migrate-v2', 'migration_backup', '*', 'pre-migrate-v2', ?1, ?2)",
            params![backup_json, now_secs],
        )?;

        let mut chosen_tier_cells: std::collections::BTreeMap<(String, String), (bool, String)> =
            std::collections::BTreeMap::new();
        let mut override_rows: Vec<(String, String, String)> = Vec::new();

        for (client_model, provider_id, upstream_model) in &legacy_mappings {
            let is_general = matches!(
                client_model.trim().to_ascii_lowercase().as_str(),
                "opus" | "sonnet" | "haiku" | "flagship" | "balanced" | "fast" | "aux"
            );
            match crate::model_alias::classify_for_migration("*", client_model) {
                crate::model_alias::MigrationPlacement::MigrateToTier(tier) => {
                    let key = (tier.as_str().to_string(), provider_id.clone());
                    if let Some((existing_general, existing_upstream)) = chosen_tier_cells.get(&key)
                    {
                        if is_general && !*existing_general {
                            chosen_tier_cells.insert(key, (true, upstream_model.clone()));
                        } else if existing_upstream != upstream_model {
                            override_rows.push((
                                client_model.clone(),
                                provider_id.clone(),
                                upstream_model.clone(),
                            ));
                        }
                    } else {
                        chosen_tier_cells.insert(key, (is_general, upstream_model.clone()));
                    }
                }
                crate::model_alias::MigrationPlacement::KeepAsOverride => {
                    override_rows.push((
                        client_model.clone(),
                        provider_id.clone(),
                        upstream_model.clone(),
                    ));
                }
            }
        }

        // Preserve any specific alias that was displaced by a general alias with a different target.
        for (client_model, provider_id, upstream_model) in &legacy_mappings {
            if let crate::model_alias::MigrationPlacement::MigrateToTier(tier) =
                crate::model_alias::classify_for_migration("*", client_model)
            {
                let key = (tier.as_str().to_string(), provider_id.clone());
                if let Some((_, chosen_upstream)) = chosen_tier_cells.get(&key) {
                    if chosen_upstream != upstream_model {
                        override_rows.push((
                            client_model.clone(),
                            provider_id.clone(),
                            upstream_model.clone(),
                        ));
                    }
                }
            }
        }

        for ((tier_str, provider_id), (_, upstream_model)) in &chosen_tier_cells {
            tx.execute(
                "INSERT OR IGNORE INTO tier_routes
                 (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
                 VALUES ('*', ?1, ?2, ?3, NULL, NULL, 'manual', ?4)",
                params![tier_str, provider_id, upstream_model, now_secs],
            )?;
        }

        for (client_model, provider_id, upstream_model) in override_rows {
            tx.execute(
                "INSERT OR IGNORE INTO model_overrides
                 (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
                 VALUES ('*', ?1, ?2, ?3, NULL, 'manual', ?4)",
                params![client_model, provider_id, upstream_model, now_secs],
            )?;
        }

        for (name, description, mappings_json) in legacy_profiles {
            let snap_id = format!("preset:profile:{name}");
            let plan_payload = serde_json::json!({
                "description": description,
                "mappings_json": mappings_json,
            })
            .to_string();
            tx.execute(
                "INSERT OR IGNORE INTO route_snapshots (id, kind, tool, name, plan_json, created_at)
                 VALUES (?1, 'preset', '*', ?2, ?3, ?4)",
                params![snap_id, name, plan_payload, now_secs],
            )?;
        }

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
            params![now_rfc3339],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Migration v3: normalize legacy kebab-case / alias tool IDs (`claude-code`,
    /// `open-code`, `oh-my-pi`, `open-claw`, `antigravity`) to canonical
    /// `ToolKind::as_str()` keys (`claude`, `opencode`, `omp`, `openclaw`, `agy`).
    /// On PK conflicts, keeps whichever row has the newer `updated_at`.
    fn migrate_canonical_tool_ids(&self) -> Result<()> {
        const LEGACY_TOOL_ALIASES: &[(&str, &str)] = &[
            ("claude-code", "claude"),
            ("open-code", "opencode"),
            ("oh-my-pi", "omp"),
            ("ohmy", "omp"),
            ("open-claw", "openclaw"),
            ("antigravity", "agy"),
        ];

        let mut conn = self.conn();
        let already: bool = conn
            .query_row(
                "SELECT 1 FROM schema_migrations WHERE version = 3",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if already {
            return Ok(());
        }

        let now_rfc3339 = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        let tx = conn.transaction()?;
        for &(legacy, canon) in LEGACY_TOOL_ALIASES {
            tx.execute(
                "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
                 SELECT ?2, tier, provider_id, upstream_model, priority, weight, source, updated_at
                 FROM tier_routes WHERE tool = ?1
                 ON CONFLICT(tool, tier, provider_id) DO UPDATE SET
                    upstream_model = excluded.upstream_model,
                    priority = excluded.priority,
                    weight = excluded.weight,
                    source = excluded.source,
                    updated_at = excluded.updated_at
                 WHERE excluded.updated_at > tier_routes.updated_at",
                params![legacy, canon],
            )?;
            tx.execute("DELETE FROM tier_routes WHERE tool = ?1", params![legacy])?;

            tx.execute(
                "INSERT INTO model_overrides (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
                 SELECT ?2, client_model, provider_id, upstream_model, priority, source, updated_at
                 FROM model_overrides WHERE tool = ?1
                 ON CONFLICT(tool, client_model, provider_id) DO UPDATE SET
                    upstream_model = excluded.upstream_model,
                    priority = excluded.priority,
                    source = excluded.source,
                    updated_at = excluded.updated_at
                 WHERE excluded.updated_at > model_overrides.updated_at",
                params![legacy, canon],
            )?;
            tx.execute(
                "DELETE FROM model_overrides WHERE tool = ?1",
                params![legacy],
            )?;

            tx.execute(
                "INSERT INTO tool_routes (tool, routes, model_override, target_protocol, updated_at)
                 SELECT ?2, routes, model_override, target_protocol, updated_at
                 FROM tool_routes WHERE tool = ?1
                 ON CONFLICT(tool) DO UPDATE SET
                    routes = excluded.routes,
                    model_override = excluded.model_override,
                    target_protocol = excluded.target_protocol,
                    updated_at = excluded.updated_at
                 WHERE excluded.updated_at > tool_routes.updated_at",
                params![legacy, canon],
            )?;
            tx.execute("DELETE FROM tool_routes WHERE tool = ?1", params![legacy])?;

            tx.execute(
                "INSERT OR IGNORE INTO providers (tool, id, base_url, key_ref, protocol, extra, is_active)
                 SELECT ?2, id, base_url, key_ref, protocol, extra, is_active
                 FROM providers WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute("DELETE FROM providers WHERE tool = ?1", params![legacy])?;

            tx.execute(
                "INSERT OR IGNORE INTO client_tokens (tool, token, created_at_secs, last_used_secs)
                 SELECT ?2, token, created_at_secs, last_used_secs
                 FROM client_tokens WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute("DELETE FROM client_tokens WHERE tool = ?1", params![legacy])?;

            tx.execute(
                "UPDATE route_snapshots SET tool = ?2 WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute(
                "UPDATE request_logs SET tool = ?2 WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute(
                "UPDATE sessions SET tool = ?2 WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute(
                "UPDATE handovers SET tool = ?2 WHERE tool = ?1",
                params![legacy, canon],
            )?;
            tx.execute(
                "UPDATE audit_logs SET client_tool = ?2 WHERE client_tool = ?1",
                params![legacy, canon],
            )?;
        }

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
            params![now_rfc3339],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Migration v4: backfill `cost_usd_micros` for historical `request_logs` and
    /// `sessions` rows whose cost was recorded as 0 due to missing model aliases
    /// or hyphen/dot formatting differences.
    pub(crate) fn migrate_backfill_request_costs(&self) -> Result<()> {
        let already: bool = {
            let conn = self.conn();
            conn.query_row(
                "SELECT 1 FROM schema_migrations WHERE version = 4",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false)
        };
        if already {
            return Ok(());
        }

        let log_candidates: Vec<(i64, String, i64, i64, i64, i64)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT id, model, prompt_tokens, completion_tokens, cached_prompt_tokens, cache_write_tokens
                 FROM request_logs
                 WHERE cost_usd_micros = 0
                   AND model IS NOT NULL
                   AND (prompt_tokens > 0 OR completion_tokens > 0 OR cached_prompt_tokens > 0 OR cache_write_tokens > 0)",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };

        let log_updates: Vec<(i64, i64)> = log_candidates
            .into_iter()
            .filter_map(
                |(id, model, prompt, completion, cached_read, cache_write)| {
                    let cost = crate::proxy::pricing::estimate_cost_with_db(
                        Some(self),
                        Some(&model),
                        prompt,
                        completion,
                        cached_read,
                        cache_write,
                    );
                    (cost > 0).then_some((id, cost))
                },
            )
            .collect();

        let session_candidates: Vec<(String, Option<String>, i64, i64)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT id, model, prompt_tokens, completion_tokens
                 FROM sessions
                 WHERE cost_usd_micros = 0
                   AND (prompt_tokens > 0 OR completion_tokens > 0)",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };

        let session_fallbacks: Vec<(String, i64)> = session_candidates
            .into_iter()
            .map(|(id, model, prompt, completion)| {
                let fallback = crate::proxy::pricing::estimate_cost_with_db(
                    Some(self),
                    model.as_deref(),
                    prompt,
                    completion,
                    0,
                    0,
                );
                (id, fallback)
            })
            .collect();

        let now_rfc3339 = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());

        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut update_log = tx.prepare(
                "UPDATE request_logs SET cost_usd_micros = ?1 WHERE id = ?2 AND cost_usd_micros = 0",
            )?;
            for (id, cost) in log_updates {
                update_log.execute(params![cost, id])?;
            }
        }
        {
            let mut sum_session_logs = tx.prepare(
                "SELECT COALESCE(SUM(cost_usd_micros), 0) FROM request_logs WHERE session_id = ?1",
            )?;
            let mut update_session = tx.prepare(
                "UPDATE sessions SET cost_usd_micros = ?1 WHERE id = ?2 AND cost_usd_micros = 0",
            )?;
            for (sid, fallback) in session_fallbacks {
                let log_sum: i64 = sum_session_logs
                    .query_row(params![sid], |r| r.get(0))
                    .unwrap_or(0);
                let cost = log_sum.max(fallback);
                if cost > 0 {
                    update_session.execute(params![cost, sid])?;
                }
            }
        }

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (4, ?1)",
            params![now_rfc3339],
        )?;
        tx.commit()?;
        Ok(())
    }
}
