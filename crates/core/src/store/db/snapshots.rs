use super::*;

impl Database {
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
