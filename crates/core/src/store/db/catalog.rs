use super::*;

impl Database {
    /// Replace persisted `provider_catalog` rows for `provider_id`.
    pub fn upsert_provider_catalog_batch(
        &self,
        provider_id: &str,
        models: &[String],
    ) -> Result<usize> {
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Ok(0);
        }
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM provider_catalog WHERE provider_id = ?1",
            params![pid],
        )?;
        let mut count = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO provider_catalog (provider_id, model_id, context_window, capabilities, fetched_at)
                 VALUES (?1, ?2, NULL, NULL, ?3)",
            )?;
            for m in models {
                let trimmed = m.trim();
                if trimmed.is_empty() {
                    continue;
                }
                stmt.execute(params![pid, trimmed, now])?;
                count += 1;
            }
        }
        tx.commit()?;
        self.bump_routing_gen();
        Ok(count)
    }

    /// List persisted `provider_catalog` entries, optionally filtered by `provider_id`.
    pub fn list_provider_catalog(
        &self,
        provider_id: Option<&str>,
    ) -> Result<Vec<ProviderCatalogRow>> {
        let conn = self.conn();
        let (sql, param): (&str, Option<String>) = match provider_id {
            Some(p) => (
                "SELECT provider_id, model_id, context_window, capabilities, fetched_at
                 FROM provider_catalog WHERE provider_id = ?1 ORDER BY model_id",
                Some(p.trim().to_string()),
            ),
            None => (
                "SELECT provider_id, model_id, context_window, capabilities, fetched_at
                 FROM provider_catalog ORDER BY provider_id, model_id",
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
                context_window: row.get::<_, Option<i64>>(2)?.map(|v| v as u32),
                capabilities: row.get(3)?,
                fetched_at: row.get(4)?,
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
