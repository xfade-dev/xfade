use super::*;

impl Database {
    /// Replace persisted `provider_catalog` rows for `provider_id` with model IDs only.
    pub fn upsert_provider_catalog_batch(
        &self,
        provider_id: &str,
        models: &[String],
    ) -> Result<usize> {
        let entries: Vec<ModelCatalogEntry> = models
            .iter()
            .map(|id| ModelCatalogEntry {
                id: id.clone(),
                context_window: None,
                max_output_tokens: None,
            })
            .collect();
        self.replace_provider_catalog("", provider_id, "", "", &entries)
    }

    pub fn upsert_provider_catalog_entries(
        &self,
        provider: &Provider,
        models: &[ModelCatalogEntry],
    ) -> Result<usize> {
        self.replace_provider_catalog(
            provider.tool.as_str(),
            &provider.id,
            provider.base_url.as_deref().unwrap_or_default(),
            provider.protocol.as_str(),
            models,
        )
    }

    fn replace_provider_catalog(
        &self,
        tool: &str,
        provider_id: &str,
        base_url: &str,
        protocol: &str,
        models: &[ModelCatalogEntry],
    ) -> Result<usize> {
        let pid = provider_id.trim();
        let base_url = base_url.trim().trim_end_matches('/');
        if pid.is_empty() {
            return Ok(0);
        }
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM provider_catalog
             WHERE tool = ?1 AND provider_id = ?2 AND base_url = ?3 AND protocol = ?4",
            params![tool, pid, base_url, protocol],
        )?;
        let mut count = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO provider_catalog
                    (tool, provider_id, base_url, protocol, model_id, context_window, max_output_tokens, capabilities, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)",
            )?;
            for m in models {
                let trimmed = m.id.trim();
                if trimmed.is_empty() {
                    continue;
                }
                stmt.execute(params![
                    tool,
                    pid,
                    base_url,
                    protocol,
                    trimmed,
                    m.context_window.map(i64::from),
                    m.max_output_tokens.map(i64::from),
                    now
                ])?;
                count += 1;
            }
        }
        tx.commit()?;
        self.bump_routing_gen();
        Ok(count)
    }

    pub fn list_provider_model_catalog(
        &self,
        provider: &Provider,
    ) -> Result<Vec<ModelCatalogEntry>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT model_id, context_window, max_output_tokens FROM provider_catalog
             WHERE tool = ?1 AND provider_id = ?2 AND base_url = ?3 AND protocol = ?4
             ORDER BY model_id",
        )?;
        let rows = stmt.query_map(
            params![
                provider.tool.as_str(),
                provider.id.trim(),
                provider
                    .base_url
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .trim_end_matches('/'),
                provider.protocol.as_str(),
            ],
            |row| {
                Ok(ModelCatalogEntry {
                    id: row.get(0)?,
                    context_window: row
                        .get::<_, Option<i64>>(1)?
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| *v > 0),
                    max_output_tokens: row
                        .get::<_, Option<i64>>(2)?
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| *v > 0),
                })
            },
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// List persisted `provider_catalog` entries, optionally filtered by `provider_id`.
    pub fn list_provider_catalog(
        &self,
        provider_id: Option<&str>,
    ) -> Result<Vec<ProviderCatalogRow>> {
        let conn = self.conn();
        let (sql, param): (&str, Option<String>) = match provider_id {
            Some(p) => (
                "SELECT provider_id, model_id,
                        CASE WHEN COUNT(DISTINCT context_window) = 1 THEN MIN(context_window) END,
                        CASE WHEN COUNT(DISTINCT max_output_tokens) = 1 THEN MIN(max_output_tokens) END,
                        MAX(capabilities), MAX(fetched_at)
                 FROM provider_catalog WHERE provider_id = ?1
                 GROUP BY provider_id, model_id ORDER BY model_id",
                Some(p.trim().to_string()),
            ),
            None => (
                "SELECT provider_id, model_id,
                        CASE WHEN COUNT(DISTINCT context_window) = 1 THEN MIN(context_window) END,
                        CASE WHEN COUNT(DISTINCT max_output_tokens) = 1 THEN MIN(max_output_tokens) END,
                        MAX(capabilities), MAX(fetched_at)
                 FROM provider_catalog GROUP BY provider_id, model_id ORDER BY provider_id, model_id",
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
            out.push(ProviderCatalogRow {
                provider_id: row.get(0)?,
                model_id: row.get(1)?,
                context_window: row
                    .get::<_, Option<i64>>(2)?
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|n| *n > 0),
                max_output_tokens: row
                    .get::<_, Option<i64>>(3)?
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|n| *n > 0),
                capabilities: row.get(4)?,
                fetched_at: row.get(5)?,
            });
        }
        Ok(out)
    }

    /// Return the most recent `fetched_at` unix timestamp in `provider_catalog`.
    pub fn latest_catalog_fetched_at(&self) -> Result<Option<i64>> {
        let ts: Option<i64> =
            self.conn()
                .query_row("SELECT MAX(fetched_at) FROM provider_catalog", [], |r| {
                    r.get(0)
                })?;
        Ok(ts)
    }
}
