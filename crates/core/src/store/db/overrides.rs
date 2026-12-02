use super::*;

impl Database {
    /// List `model_overrides` rows, optionally filtered to a single `tool`.
    pub fn list_model_overrides(&self, tool: Option<&str>) -> Result<Vec<ModelOverrideRow>> {
        let conn = self.conn();
        let (sql, param): (&str, Option<String>) = match tool {
            Some(t) => (
                "SELECT tool, client_model, provider_id, upstream_model, priority, source, updated_at
                 FROM model_overrides WHERE tool = ?1
                 ORDER BY client_model, COALESCE(priority, 2147483647), provider_id",
                Some(t.trim().to_string()),
            ),
            None => (
                "SELECT tool, client_model, provider_id, upstream_model, priority, source, updated_at
                 FROM model_overrides
                 ORDER BY tool, client_model, COALESCE(priority, 2147483647), provider_id",
                None,
            ),
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = match param {
            Some(p) => stmt.query(params![p])?,
            None => stmt.query([])?,
        };
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let source_str: String = row.get(5)?;
            out.push(ModelOverrideRow {
                tool: row.get(0)?,
                client_model: row.get(1)?,
                provider_id: row.get(2)?,
                upstream_model: row.get(3)?,
                priority: row.get::<_, Option<i64>>(4)?.map(|v| v as i32),
                source: crate::model_alias::RouteSource::parse(&source_str),
                updated_at: row.get(6)?,
            });
        }
        Ok(out)
    }

    /// Retrieve overrides for `(tool, client_model)`.
    pub fn get_overrides_for_model(
        &self,
        tool: &str,
        client_model: &str,
    ) -> Result<Vec<ModelOverrideRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT tool, client_model, provider_id, upstream_model, priority, source, updated_at
             FROM model_overrides
             WHERE tool = ?1 AND client_model = ?2
             ORDER BY COALESCE(priority, 2147483647), provider_id",
        )?;
        let mut rows = stmt.query(params![tool.trim(), client_model.trim()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let source_str: String = row.get(5)?;
            out.push(ModelOverrideRow {
                tool: row.get(0)?,
                client_model: row.get(1)?,
                provider_id: row.get(2)?,
                upstream_model: row.get(3)?,
                priority: row.get::<_, Option<i64>>(4)?.map(|v| v as i32),
                source: crate::model_alias::RouteSource::parse(&source_str),
                updated_at: row.get(6)?,
            });
        }
        Ok(out)
    }

    /// Upsert a single row in `model_overrides`.
    pub fn upsert_model_override(
        &self,
        tool: &str,
        client_model: &str,
        provider_id: &str,
        upstream_model: &str,
        priority: Option<i32>,
        source: crate::model_alias::RouteSource,
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        self.conn().execute(
            "INSERT INTO model_overrides (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(tool, client_model, provider_id) DO UPDATE SET
                upstream_model = excluded.upstream_model,
                priority = excluded.priority,
                source = excluded.source,
                updated_at = excluded.updated_at",
            params![
                tool.trim(),
                client_model.trim(),
                provider_id.trim(),
                upstream_model.trim(),
                priority.map(|p| p as i64),
                source.as_str(),
                now,
            ],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Delete a row from `model_overrides`.
    pub fn delete_model_override(
        &self,
        tool: &str,
        client_model: &str,
        provider_id: &str,
    ) -> Result<bool> {
        let affected = self.conn().execute(
            "DELETE FROM model_overrides WHERE tool = ?1 AND client_model = ?2 AND provider_id = ?3",
            params![tool.trim(), client_model.trim(), provider_id.trim()],
        )?;
        self.bump_routing_gen();
        Ok(affected > 0)
    }
}
