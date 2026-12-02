use super::*;

impl Database {
    /// Insert or update (does not touch is_active).
    pub fn upsert(&self, p: &Provider) -> Result<()> {
        self.conn().execute(
            "INSERT INTO providers (tool, id, base_url, key_ref, protocol, extra, is_active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (tool, id) DO UPDATE SET
                base_url = excluded.base_url,
                key_ref = excluded.key_ref,
                protocol = excluded.protocol,
                extra = excluded.extra",
            params![
                p.tool.as_str(),
                p.id,
                p.base_url,
                p.key_ref,
                p.protocol.as_str(),
                serde_json::to_string(&p.extra)?,
                p.is_active as i64,
            ],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    pub fn get(&self, tool: ToolKind, id: &str) -> Result<Option<Provider>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT tool, id, base_url, key_ref, extra, is_active, protocol FROM providers
             WHERE tool = ?1 AND id = ?2",
        )?;
        let mut rows = stmt.query(params![tool.as_str(), id])?;
        match rows.next()? {
            Some(row) => Ok(Some(row_to_provider(row)?)),
            None => Ok(None),
        }
    }

    pub fn list(&self, tool: Option<ToolKind>) -> Result<Vec<Provider>> {
        let (sql, param): (&str, Option<String>) = match tool {
            Some(t) => (
                "SELECT tool, id, base_url, key_ref, extra, is_active, protocol FROM providers
                 WHERE tool = ?1 ORDER BY id",
                Some(t.as_str().to_string()),
            ),
            None => (
                "SELECT tool, id, base_url, key_ref, extra, is_active, protocol FROM providers
                 ORDER BY tool, id",
                None,
            ),
        };
        let conn = self.conn();
        let mut stmt = conn.prepare(sql)?;
        let mut rows = match param {
            Some(p) => stmt.query(params![p])?,
            None => stmt.query([])?,
        };
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_provider(row)?);
        }
        Ok(out)
    }

    /// Set active exclusively within a tool.
    pub fn set_active(&self, tool: ToolKind, id: &str) -> Result<()> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE providers SET is_active = 0 WHERE tool = ?1",
            params![tool.as_str()],
        )?;
        let n = tx.execute(
            "UPDATE providers SET is_active = 1 WHERE tool = ?1 AND id = ?2",
            params![tool.as_str(), id],
        )?;
        if n == 0 {
            return Err(CoreError::ProviderNotFound(format!("{tool}/{id}")));
        }
        tx.commit()?;
        self.bump_routing_gen();
        Ok(())
    }

    pub fn delete(&self, tool: ToolKind, id: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM providers WHERE tool = ?1 AND id = ?2",
            params![tool.as_str(), id],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Update a provider's key_ref (used by keyring migration: agent-switch/ prefix → xfade/).
    pub fn update_key_ref(&self, tool: ToolKind, id: &str, new_key_ref: &str) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE providers SET key_ref = ?1 WHERE tool = ?2 AND id = ?3",
            params![new_key_ref, tool.as_str(), id],
        )?;
        if n == 0 {
            return Err(CoreError::ProviderNotFound(format!("{tool}/{id}")));
        }
        Ok(())
    }
}

fn row_to_provider(row: &rusqlite::Row) -> rusqlite::Result<Provider> {
    let tool_str: String = row.get(0)?;
    let extra_str: String = row.get(4)?;
    let protocol_str: Option<String> = row.get(6).ok();
    let protocol = protocol_str
        .as_deref()
        .and_then(|s| s.parse().ok())
        .unwrap_or(crate::models::ProviderProtocol::Chat);
    Ok(Provider {
        tool: tool_str.parse().map_err(|e: String| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e.to_string(),
                )),
            )
        })?,
        id: row.get(1)?,
        base_url: row.get(2)?,
        key_ref: row.get(3)?,
        protocol,
        extra: serde_json::from_str(&extra_str).unwrap_or_else(|e| {
            eprintln!(
                "[xfade] WARNING: invalid JSON in provider extra field for id={}: {e}",
                row.get::<_, String>(1).unwrap_or_default()
            );
            serde_json::Value::Null
        }),
        is_active: row.get::<_, i64>(5)? != 0,
    })
}
