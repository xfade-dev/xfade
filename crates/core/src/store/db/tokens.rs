use super::*;

impl Database {
    pub fn upsert_client_token(&self, tool: &str, token: &str, created_at_secs: u64) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO client_tokens (tool, token, created_at_secs, last_used_secs)
             VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(tool) DO UPDATE SET token = excluded.token, created_at_secs = excluded.created_at_secs",
            params![tool, token, created_at_secs as i64],
        )?;
        Ok(())
    }

    pub fn get_client_token(&self, tool: &str) -> Result<Option<(String, u64, Option<u64>)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT token, created_at_secs, last_used_secs FROM client_tokens WHERE tool = ?1",
        )?;
        let mut rows = stmt.query(params![tool])?;
        if let Some(row) = rows.next()? {
            let token: String = row.get(0)?;
            let created_at: i64 = row.get(1)?;
            let last_used: Option<i64> = row.get(2)?;
            Ok(Some((
                token,
                created_at as u64,
                last_used.map(|x| x as u64),
            )))
        } else {
            Ok(None)
        }
    }

    pub fn list_client_tokens(&self) -> Result<Vec<ClientTokenRow>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT tool, token, created_at_secs, last_used_secs FROM client_tokens ORDER BY tool",
        )?;
        let rows = stmt.query_map([], |row| {
            let tool: String = row.get(0)?;
            let token: String = row.get(1)?;
            let created_at: i64 = row.get(2)?;
            let last_used: Option<i64> = row.get(3)?;
            Ok((tool, token, created_at as u64, last_used.map(|x| x as u64)))
        })?;
        let mut result = Vec::new();
        for r in rows {
            result.push(r?);
        }
        Ok(result)
    }

    pub fn update_client_token_last_used(&self, tool: &str, last_used_secs: u64) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "UPDATE client_tokens SET last_used_secs = ?1 WHERE tool = ?2",
            params![last_used_secs as i64, tool],
        )?;
        Ok(())
    }

    /// Persist a profile-scoped loopback token.
    pub fn upsert_profile_token(
        &self,
        token: &str,
        tool: &str,
        profile: &str,
        created_at_secs: u64,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO profile_tokens (token, tool, profile, created_at_secs)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(token) DO UPDATE SET
                tool = excluded.tool,
                profile = excluded.profile,
                created_at_secs = excluded.created_at_secs",
            params![token, tool, profile.trim(), created_at_secs as i64],
        )?;
        Ok(())
    }

    /// List all persisted profile-scoped tokens as `(token, tool, profile)`.
    pub fn list_profile_tokens(&self) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT token, tool, profile FROM profile_tokens ORDER BY tool, profile, token",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Delete all profile-scoped tokens bound to `profile`.
    pub fn delete_profile_tokens_for_profile(&self, profile: &str) -> Result<usize> {
        let affected = self.conn().execute(
            "DELETE FROM profile_tokens WHERE profile = ?1",
            params![profile.trim()],
        )?;
        Ok(affected)
    }
}
