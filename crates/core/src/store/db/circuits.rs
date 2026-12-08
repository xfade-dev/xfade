use super::*;

impl Database {
    /// Save (upsert) a circuit breaker state for a provider.
    pub fn save_circuit(&self, provider_id: &str, circuit: &crate::proxy::Circuit) -> Result<()> {
        self.conn().execute(
            "INSERT INTO circuit_state (provider_id, fails, cooldown_until_secs)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (provider_id) DO UPDATE SET
                fails = excluded.fails,
                cooldown_until_secs = excluded.cooldown_until_secs",
            params![provider_id, circuit.fails, circuit.cooldown_until_secs],
        )?;
        Ok(())
    }

    /// Remove a circuit breaker state (provider recovered).
    pub fn delete_circuit(&self, provider_id: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM circuit_state WHERE provider_id = ?1",
            params![provider_id],
        )?;
        Ok(())
    }

    /// Load all persisted circuit states on startup.
    pub fn load_circuits(
        &self,
    ) -> Result<std::collections::HashMap<String, crate::proxy::Circuit>> {
        self.flush_writes();
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT provider_id, fails, cooldown_until_secs FROM circuit_state")?;
        let mut rows = stmt.query([])?;
        let mut map = std::collections::HashMap::new();
        while let Some(row) = rows.next()? {
            map.insert(
                row.get(0)?,
                crate::proxy::Circuit {
                    fails: row.get(1)?,
                    cooldown_until_secs: row.get(2)?,
                },
            );
        }
        Ok(map)
    }
}
