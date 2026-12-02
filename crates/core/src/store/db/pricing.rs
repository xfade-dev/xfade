use super::*;

impl Database {
    /// Insert or update a model pricing entry.
    pub fn upsert_model_pricing(&self, row: &DynamicPriceRow) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO model_pricing (
                model_pattern, input_micros_per_m, output_micros_per_m,
                cache_read_micros_per_m, cache_write_micros_per_m, source, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(model_pattern, source) DO UPDATE SET
                input_micros_per_m = excluded.input_micros_per_m,
                output_micros_per_m = excluded.output_micros_per_m,
                cache_read_micros_per_m = excluded.cache_read_micros_per_m,
                cache_write_micros_per_m = excluded.cache_write_micros_per_m,
                updated_at = excluded.updated_at",
            rusqlite::params![
                row.model_pattern,
                row.input_micros_per_m,
                row.output_micros_per_m,
                row.cache_read_micros_per_m,
                row.cache_write_micros_per_m,
                row.source,
                row.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Atomically insert or update multiple model pricing entries in a transaction.
    pub fn batch_upsert_model_pricing(&self, rows: &[DynamicPriceRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO model_pricing (
                    model_pattern, input_micros_per_m, output_micros_per_m,
                    cache_read_micros_per_m, cache_write_micros_per_m, source, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(model_pattern, source) DO UPDATE SET
                    input_micros_per_m = excluded.input_micros_per_m,
                    output_micros_per_m = excluded.output_micros_per_m,
                    cache_read_micros_per_m = excluded.cache_read_micros_per_m,
                    cache_write_micros_per_m = excluded.cache_write_micros_per_m,
                    updated_at = excluded.updated_at",
            )?;
            for row in rows {
                stmt.execute(rusqlite::params![
                    row.model_pattern,
                    row.input_micros_per_m,
                    row.output_micros_per_m,
                    row.cache_read_micros_per_m,
                    row.cache_write_micros_per_m,
                    row.source,
                    row.updated_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(rows.len())
    }

    /// Delete a single custom model pricing entry by pattern.
    pub fn delete_model_pricing(&self, pattern: &str) -> Result<bool> {
        let conn = self.conn();
        let rows = conn.execute(
            "DELETE FROM model_pricing WHERE model_pattern = ?1 AND source = 'custom'",
            rusqlite::params![pattern],
        )?;
        Ok(rows > 0)
    }

    /// Remove all synced pricing entries, preserving custom user overrides.
    pub fn clear_synced_model_pricing(&self) -> Result<usize> {
        let conn = self.conn();
        let rows = conn.execute("DELETE FROM model_pricing WHERE source = 'synced'", [])?;
        Ok(rows)
    }

    /// List all dynamic model pricing entries ordered alphabetically.
    pub fn list_model_pricing(&self) -> Result<Vec<DynamicPriceRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT model_pattern, input_micros_per_m, output_micros_per_m,
                    cache_read_micros_per_m, cache_write_micros_per_m, source, updated_at
             FROM model_pricing
             ORDER BY model_pattern ASC, CASE source WHEN 'synced' THEN 0 ELSE 1 END ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(DynamicPriceRow {
                model_pattern: row.get(0)?,
                input_micros_per_m: row.get(1)?,
                output_micros_per_m: row.get(2)?,
                cache_read_micros_per_m: row.get(3)?,
                cache_write_micros_per_m: row.get(4)?,
                source: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    /// Resolve dynamic pricing for a model name.
    ///
    /// Checks both the model name and an optional canonical name against `model_pattern`.
    /// Resolution precedence:
    /// 1. Fast exact match index seek (`model_pattern IN (?1, ?2)`).
    /// 2. Delimiter-checked prefix match (`LENGTH(model_pattern) DESC`).
    /// 3. Custom overrides (`source = 'custom'`) over synced entries (`source = 'synced'`).
    pub fn find_dynamic_model_price(
        &self,
        model: &str,
        canonical: Option<&str>,
    ) -> Result<Option<DynamicPriceRow>> {
        let model_trimmed = model.trim().to_lowercase();
        if model_trimmed.is_empty() {
            return Ok(None);
        }
        let canonical_str = canonical.unwrap_or("").trim().to_lowercase();
        let conn = self.conn();

        // Stage 1: Fast exact-match lookup using PRIMARY KEY index
        let mut stmt_exact = conn.prepare(
            "SELECT model_pattern, input_micros_per_m, output_micros_per_m,
                    cache_read_micros_per_m, cache_write_micros_per_m, source, updated_at
             FROM model_pricing
             WHERE model_pattern = ?1 OR (?2 != '' AND model_pattern = ?2)
             ORDER BY
                 CASE source WHEN 'custom' THEN 0 ELSE 1 END ASC
             LIMIT 1",
        )?;
        let mut exact_rows = stmt_exact.query(rusqlite::params![model_trimmed, canonical_str])?;
        if let Some(row) = exact_rows.next()? {
            return Ok(Some(DynamicPriceRow {
                model_pattern: row.get(0)?,
                input_micros_per_m: row.get(1)?,
                output_micros_per_m: row.get(2)?,
                cache_read_micros_per_m: row.get(3)?,
                cache_write_micros_per_m: row.get(4)?,
                source: row.get(5)?,
                updated_at: row.get(6)?,
            }));
        }
        drop(exact_rows);
        drop(stmt_exact);

        // Stage 2: Prefix lookup with delimiter check to avoid collisions (e.g. 'gpt-4' vs 'gpt-4o')
        let mut stmt_prefix = conn.prepare(
            "SELECT model_pattern, input_micros_per_m, output_micros_per_m,
                    cache_read_micros_per_m, cache_write_micros_per_m, source, updated_at
             FROM model_pricing
             WHERE model_pattern != ''
               AND (
                   (LENGTH(?1) > LENGTH(model_pattern)
                    AND SUBSTR(?1, 1, LENGTH(model_pattern)) = model_pattern
                    AND SUBSTR(?1, LENGTH(model_pattern) + 1, 1) IN ('-', ':', '.', '/'))
                OR (?2 != ''
                    AND LENGTH(?2) > LENGTH(model_pattern)
                    AND SUBSTR(?2, 1, LENGTH(model_pattern)) = model_pattern
                    AND SUBSTR(?2, LENGTH(model_pattern) + 1, 1) IN ('-', ':', '.', '/'))
               )
             ORDER BY
                 CASE source WHEN 'custom' THEN 0 ELSE 1 END ASC,
                 LENGTH(model_pattern) DESC
             LIMIT 1",
        )?;
        let mut rows = stmt_prefix.query(rusqlite::params![model_trimmed, canonical_str])?;
        if let Some(row) = rows.next()? {
            Ok(Some(DynamicPriceRow {
                model_pattern: row.get(0)?,
                input_micros_per_m: row.get(1)?,
                output_micros_per_m: row.get(2)?,
                cache_read_micros_per_m: row.get(3)?,
                cache_write_micros_per_m: row.get(4)?,
                source: row.get(5)?,
                updated_at: row.get(6)?,
            }))
        } else {
            Ok(None)
        }
    }
}
