use super::*;

pub enum TxTierOp<'a> {
    Upsert {
        tier: crate::model_alias::Tier,
        provider_id: &'a str,
        upstream_model: &'a str,
        priority: Option<i32>,
    },
    Delete {
        tier: crate::model_alias::Tier,
        provider_id: &'a str,
    },
}

pub enum TxOverrideOp<'a> {
    Upsert {
        client_model: &'a str,
        provider_id: &'a str,
        upstream_model: &'a str,
        priority: Option<i32>,
    },
    Delete {
        client_model: &'a str,
        provider_id: &'a str,
    },
}

impl Database {
    /// Atomically persist an undo snapshot and apply tier-route / model-override
    /// mutations for `tool` inside a single SQLite transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_route_plan_tx(
        &self,
        tool: &str,
        snapshot_id: &str,
        snapshot_json: &str,
        source: crate::model_alias::RouteSource,
        tier_ops: &[TxTierOp<'_>],
        clear_tool_overrides: bool,
        override_ops: &[TxOverrideOp<'_>],
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let tool_trimmed = tool.trim();
        let source_str = source.as_str();
        let mut conn = self.conn();
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT OR REPLACE INTO route_snapshots (id, kind, tool, name, plan_json, created_at)
             VALUES (?1, 'undo', ?2, ?3, ?4, ?5)",
            params![
                snapshot_id.trim(),
                tool_trimmed,
                snapshot_id.trim(),
                snapshot_json,
                now
            ],
        )?;

        for op in tier_ops {
            match op {
                TxTierOp::Upsert {
                    tier,
                    provider_id,
                    upstream_model,
                    priority,
                } => {
                    tx.execute(
                        "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)
                         ON CONFLICT(tool, tier, provider_id) DO UPDATE SET
                            upstream_model = excluded.upstream_model,
                            priority = excluded.priority,
                            weight = excluded.weight,
                            source = excluded.source,
                            updated_at = excluded.updated_at",
                        params![
                            tool_trimmed,
                            tier.as_str(),
                            provider_id.trim(),
                            upstream_model.trim(),
                            priority.map(|p| p as i64),
                            source_str,
                            now,
                        ],
                    )?;
                }
                TxTierOp::Delete { tier, provider_id } => {
                    tx.execute(
                        "DELETE FROM tier_routes WHERE tool = ?1 AND tier = ?2 AND provider_id = ?3",
                        params![tool_trimmed, tier.as_str(), provider_id.trim()],
                    )?;
                }
            }
        }

        if clear_tool_overrides {
            tx.execute(
                "DELETE FROM model_overrides WHERE tool = ?1",
                params![tool_trimmed],
            )?;
        }

        for op in override_ops {
            match op {
                TxOverrideOp::Upsert {
                    client_model,
                    provider_id,
                    upstream_model,
                    priority,
                } => {
                    tx.execute(
                        "INSERT INTO model_overrides (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT(tool, client_model, provider_id) DO UPDATE SET
                            upstream_model = excluded.upstream_model,
                            priority = excluded.priority,
                            source = excluded.source,
                            updated_at = excluded.updated_at",
                        params![
                            tool_trimmed,
                            client_model.trim(),
                            provider_id.trim(),
                            upstream_model.trim(),
                            priority.map(|p| p as i64),
                            source_str,
                            now,
                        ],
                    )?;
                }
                TxOverrideOp::Delete {
                    client_model,
                    provider_id,
                } => {
                    tx.execute(
                        "DELETE FROM model_overrides WHERE tool = ?1 AND client_model = ?2 AND provider_id = ?3",
                        params![tool_trimmed, client_model.trim(), provider_id.trim()],
                    )?;
                }
            }
        }

        tx.commit()?;
        self.bump_routing_gen();
        Ok(())
    }
    /// Save a `route_snapshots` entry (`preset`, `undo`, `migration_backup`).
    pub fn save_route_snapshot(
        &self,
        id: &str,
        kind: &str,
        tool: &str,
        name: &str,
        plan_json: &str,
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        self.conn().execute(
            "INSERT OR REPLACE INTO route_snapshots (id, kind, tool, name, plan_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id.trim(),
                kind.trim(),
                tool.trim(),
                name.trim(),
                plan_json,
                now
            ],
        )?;
        Ok(())
    }

    /// List `route_snapshots` filtered by optional `tool` and `kind`, newest first.
    pub fn list_route_snapshots(
        &self,
        tool: Option<&str>,
        kind: Option<&str>,
    ) -> Result<Vec<RouteSnapshotRow>> {
        let conn = self.conn();
        let mut sql = String::from(
            "SELECT id, kind, tool, name, plan_json, created_at FROM route_snapshots WHERE 1=1",
        );
        let mut bind_vals: Vec<String> = Vec::new();
        if let Some(t) = tool {
            bind_vals.push(t.trim().to_string());
            sql.push_str(&format!(" AND tool = ?{}", bind_vals.len()));
        }
        if let Some(k) = kind {
            bind_vals.push(k.trim().to_string());
            sql.push_str(&format!(" AND kind = ?{}", bind_vals.len()));
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC");

        let mut stmt = conn.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = bind_vals
            .iter()
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let mut rows = stmt.query(params_refs.as_slice())?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(RouteSnapshotRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                tool: row.get(2)?,
                name: row.get(3)?,
                plan_json: row.get(4)?,
                created_at: row.get(5)?,
            });
        }
        Ok(out)
    }

    /// Fetch a single `route_snapshots` entry by `id`.
    pub fn get_route_snapshot(&self, id: &str) -> Result<Option<RouteSnapshotRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, kind, tool, name, plan_json, created_at FROM route_snapshots WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id.trim()])?;
        match rows.next()? {
            Some(row) => Ok(Some(RouteSnapshotRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                tool: row.get(2)?,
                name: row.get(3)?,
                plan_json: row.get(4)?,
                created_at: row.get(5)?,
            })),
            None => Ok(None),
        }
    }
}
