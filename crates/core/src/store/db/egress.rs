use super::*;

impl Database {
    pub fn get_egress_policy(&self) -> Result<EgressPolicy> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT policy FROM egress_policy WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let s: String = row.get(0)?;
            Ok(s.parse().unwrap_or(EgressPolicy::Registered))
        } else {
            Ok(EgressPolicy::Registered)
        }
    }

    pub fn set_egress_policy(&self, policy: EgressPolicy) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO egress_policy (id, policy) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET policy = excluded.policy",
            params![policy.to_string()],
        )?;
        Ok(())
    }

    pub fn add_egress_domain(&self, domain: &str) -> Result<()> {
        let norm = normalize_domain(domain);
        if norm.is_empty() {
            return Ok(());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let conn = self.conn();
        conn.execute(
            "INSERT OR IGNORE INTO egress_whitelist (domain, created_at_secs) VALUES (?1, ?2)",
            params![norm, now as i64],
        )?;
        Ok(())
    }

    pub fn remove_egress_domain(&self, domain: &str) -> Result<bool> {
        let norm = normalize_domain(domain);
        let conn = self.conn();
        let changed = conn.execute(
            "DELETE FROM egress_whitelist WHERE domain = ?1",
            params![norm],
        )?;
        Ok(changed > 0)
    }

    pub fn list_egress_domains(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT domain FROM egress_whitelist ORDER BY domain")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row.get(0)?);
        }
        Ok(out)
    }

    pub fn is_domain_allowed(&self, domain: &str) -> Result<bool> {
        if self.get_egress_policy()? == EgressPolicy::Unrestricted {
            return Ok(true);
        }
        let norm = normalize_domain(domain);
        if norm.is_empty() {
            return Ok(false);
        }
        if norm == "localhost"
            || norm
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        {
            return Ok(true);
        }

        let conn = self.conn();
        // 1. Check custom whitelist table
        let mut stmt = conn.prepare("SELECT 1 FROM egress_whitelist WHERE domain = ?1")?;
        let mut rows = stmt.query(params![norm])?;
        if rows.next()?.is_some() {
            return Ok(true);
        }

        // 2. Check registered provider domains
        let mut stmt = conn.prepare("SELECT base_url FROM providers WHERE base_url IS NOT NULL")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let url_str: String = row.get(0)?;
            let p_domain = normalize_domain(&url_str);
            if p_domain == norm {
                return Ok(true);
            }
        }

        Ok(false)
    }

    // ── Sessions & handovers ──────────────────────────────────────────────
}
