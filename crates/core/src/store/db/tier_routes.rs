use super::*;

impl Database {
    /// List `tier_routes` rows, optionally filtered to a single `tool` (or `'*'`).
    pub fn list_tier_routes(&self, tool: Option<&str>) -> Result<Vec<TierRouteRow>> {
        let conn = self.conn();
        let (sql, param): (&str, Option<String>) = match tool {
            Some(t) => (
                "SELECT tool, tier, provider_id, upstream_model, priority, weight, source, updated_at
                 FROM tier_routes WHERE tool = ?1
                 ORDER BY tier, COALESCE(priority, 2147483647), provider_id",
                Some(t.trim().to_string()),
            ),
            None => (
                "SELECT tool, tier, provider_id, upstream_model, priority, weight, source, updated_at
                 FROM tier_routes
                 ORDER BY tool, tier, COALESCE(priority, 2147483647), provider_id",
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
            let tier_str: String = row.get(1)?;
            let Some(tier) = crate::model_alias::Tier::parse(&tier_str) else {
                continue;
            };
            let source_str: String = row.get(6)?;
            out.push(TierRouteRow {
                tool: row.get(0)?,
                tier,
                provider_id: row.get(2)?,
                upstream_model: row.get(3)?,
                priority: row.get::<_, Option<i64>>(4)?.map(|v| v as i32),
                weight: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                source: crate::model_alias::RouteSource::parse(&source_str),
                updated_at: row.get(7)?,
            });
        }
        Ok(out)
    }

    /// Upsert a single cell in `tier_routes`.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_tier_route(
        &self,
        tool: &str,
        tier: crate::model_alias::Tier,
        provider_id: &str,
        upstream_model: &str,
        priority: Option<i32>,
        weight: Option<u32>,
        source: crate::model_alias::RouteSource,
    ) -> Result<()> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        self.conn().execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(tool, tier, provider_id) DO UPDATE SET
                upstream_model = excluded.upstream_model,
                priority = excluded.priority,
                weight = excluded.weight,
                source = excluded.source,
                updated_at = excluded.updated_at",
            params![
                tool.trim(),
                tier.as_str(),
                provider_id.trim(),
                upstream_model.trim(),
                priority.map(|p| p as i64),
                weight.map(|w| w as i64),
                source.as_str(),
                now,
            ],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Delete a single cell from `tier_routes`.
    pub fn delete_tier_route(
        &self,
        tool: &str,
        tier: crate::model_alias::Tier,
        provider_id: &str,
    ) -> Result<bool> {
        let affected = self.conn().execute(
            "DELETE FROM tier_routes WHERE tool = ?1 AND tier = ?2 AND provider_id = ?3",
            params![tool.trim(), tier.as_str(), provider_id.trim()],
        )?;
        self.bump_routing_gen();
        Ok(affected > 0)
    }
}
