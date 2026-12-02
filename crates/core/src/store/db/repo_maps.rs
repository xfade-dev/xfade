use super::*;

impl Database {
    /// Cache a repo map (analyzer fingerprint + payload) keyed by root path.
    pub fn save_repo_map(&self, root_path: &str, fingerprint: &str, map_json: &str) -> Result<()> {
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        self.conn().execute(
            "INSERT OR REPLACE INTO repo_maps (root_path, fingerprint, map_json, generated_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![root_path, fingerprint, map_json, now],
        )?;
        Ok(())
    }

    /// Fetch a cached repo map: (fingerprint, map_json).
    pub fn get_repo_map(&self, root_path: &str) -> Result<Option<(String, String)>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT fingerprint, map_json FROM repo_maps WHERE root_path = ?1")?;
        let mut rows = stmt.query(params![root_path])?;
        match rows.next()? {
            Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
            None => Ok(None),
        }
    }

    /// The most recently *written* repo map: (root_path, map_json). Ordered
    /// by rowid (INSERT OR REPLACE re-allocates it), so re-saving a root
    /// makes it the latest regardless of timestamp granularity.
    pub fn latest_repo_map(&self) -> Result<Option<(String, String)>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT root_path, map_json FROM repo_maps ORDER BY rowid DESC LIMIT 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
            None => Ok(None),
        }
    }
}
