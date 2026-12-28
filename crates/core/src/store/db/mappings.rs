use super::*;

impl Database {
    /// Retrieve all configured client model aliases and their per-provider mappings.
    pub fn get_model_mappings(&self) -> Result<ModelMappings> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT client_model, provider_id, upstream_model FROM model_mappings ORDER BY client_model, provider_id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = ModelMappings::new();
        while let Some(row) = rows.next()? {
            let client_model: String = row.get(0)?;
            let provider_id: String = row.get(1)?;
            let upstream_model: String = row.get(2)?;
            out.entry(client_model)
                .or_default()
                .insert(provider_id, upstream_model);
        }
        Ok(out)
    }

    /// Retrieve per-provider mappings for a specific client model alias.
    pub fn get_mappings_for_client_model(&self, client_model: &str) -> Result<ProviderModelMap> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT provider_id, upstream_model FROM model_mappings WHERE client_model = ?1 ORDER BY provider_id",
        )?;
        let mut rows = stmt.query(params![client_model.trim()])?;
        let mut out = ProviderModelMap::new();
        while let Some(row) = rows.next()? {
            let provider_id: String = row.get(0)?;
            let upstream_model: String = row.get(1)?;
            out.insert(provider_id, upstream_model);
        }
        Ok(out)
    }

    /// Add or update a single model mapping entry: (client_model, provider_id) -> upstream_model.
    pub fn set_model_mapping(
        &self,
        client_model: &str,
        provider_id: &str,
        upstream_model: &str,
    ) -> Result<()> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO model_mappings (client_model, provider_id, upstream_model)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(client_model, provider_id) DO UPDATE SET upstream_model = excluded.upstream_model",
            params![client_model.trim(), provider_id.trim(), upstream_model.trim()],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Add or update multiple model mapping entries for a client model alias in a transaction.
    pub fn set_model_mappings_batch(
        &self,
        client_model: &str,
        mappings: &[(String, String)],
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO model_mappings (client_model, provider_id, upstream_model)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(client_model, provider_id) DO UPDATE SET upstream_model = excluded.upstream_model",
            )?;
            for (provider_id, upstream_model) in mappings {
                stmt.execute(params![
                    client_model.trim(),
                    provider_id.trim(),
                    upstream_model.trim()
                ])?;
            }
        }
        tx.commit()?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Remove a mapping for a client model alias.
    /// If `provider_id` is Some, deletes only that provider mapping.
    /// If `provider_id` is None, deletes all provider mappings under that alias.
    /// Returns true if at least one row was deleted.
    pub fn remove_model_mapping(
        &self,
        client_model: &str,
        provider_id: Option<&str>,
    ) -> Result<bool> {
        let conn = self.conn();
        let affected = match provider_id {
            Some(pid) => conn.execute(
                "DELETE FROM model_mappings WHERE client_model = ?1 AND provider_id = ?2",
                params![client_model.trim(), pid.trim()],
            )?,
            None => conn.execute(
                "DELETE FROM model_mappings WHERE client_model = ?1",
                params![client_model.trim()],
            )?,
        };
        self.bump_routing_gen();
        Ok(affected > 0)
    }

    /// Clear all model mappings across all client model aliases.
    pub fn clear_model_mappings(&self) -> Result<()> {
        self.conn().execute("DELETE FROM model_mappings", [])?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Apply a batch of `(client_model, provider_id, upstream_model)` rules in a single transaction.
    /// When `replace` is true, existing rules are cleared first, unless `entries` contains no valid
    /// non-empty rules (in which case it refuses to wipe existing mappings).
    pub fn apply_model_mappings_batch(
        &self,
        entries: &[(String, String, String)],
        replace: bool,
    ) -> Result<usize> {
        let valid: Vec<(&str, &str, &str)> = entries
            .iter()
            .filter_map(|(alias, provider_id, upstream_model)| {
                let a = alias.trim();
                let p = provider_id.trim();
                let u = upstream_model.trim();
                if a.is_empty() || p.is_empty() || u.is_empty() {
                    None
                } else {
                    Some((a, p, u))
                }
            })
            .collect();

        if replace && valid.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "model_mappings".into(),
                msg: "refusing to replace all model mappings with 0 resolved rules; use `clear` to remove all mappings".into(),
            });
        }

        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if replace {
            tx.execute("DELETE FROM model_mappings", [])?;
        }
        let mut count = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO model_mappings (client_model, provider_id, upstream_model)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(client_model, provider_id) DO UPDATE SET upstream_model = excluded.upstream_model",
            )?;
            for (a, p, u) in valid {
                stmt.execute(params![a, p, u])?;
                count += 1;
            }
        }
        tx.commit()?;
        self.bump_routing_gen();
        Ok(count)
    }

    /// List all saved model map profiles ordered by name.
    pub fn list_model_map_profiles(&self) -> Result<Vec<ModelMapProfile>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT name, description, mappings_json, bundle_json, is_active, updated_at
             FROM model_map_profiles ORDER BY name",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mappings_json: String = row.get(2)?;
            let mappings: ModelMappings = serde_json::from_str(&mappings_json)?;
            let bundle_json: Option<String> = row.get(3)?;
            let bundle: Option<crate::models::ModelMapProfileBundle> = match bundle_json {
                Some(ref raw) if !raw.trim().is_empty() => Some(serde_json::from_str(raw)?),
                _ => None,
            };
            out.push(ModelMapProfile {
                name: row.get(0)?,
                description: row.get(1)?,
                mappings,
                bundle,
                is_active: row.get::<_, i64>(4)? != 0,
                updated_at: row.get(5)?,
            });
        }
        Ok(out)
    }

    /// Fetch a single model map profile by name.
    pub fn get_model_map_profile(&self, name: &str) -> Result<Option<ModelMapProfile>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT name, description, mappings_json, bundle_json, is_active, updated_at
             FROM model_map_profiles WHERE name = ?1",
        )?;
        let mut rows = stmt.query(params![name.trim()])?;
        match rows.next()? {
            Some(row) => {
                let mappings_json: String = row.get(2)?;
                let mappings: ModelMappings = serde_json::from_str(&mappings_json)?;
                let bundle_json: Option<String> = row.get(3)?;
                let bundle: Option<crate::models::ModelMapProfileBundle> = match bundle_json {
                    Some(ref raw) if !raw.trim().is_empty() => Some(serde_json::from_str(raw)?),
                    _ => None,
                };
                Ok(Some(ModelMapProfile {
                    name: row.get(0)?,
                    description: row.get(1)?,
                    mappings,
                    bundle,
                    is_active: row.get::<_, i64>(4)? != 0,
                    updated_at: row.get(5)?,
                }))
            }
            None => Ok(None),
        }
    }

    /// Save (or overwrite) a named model map profile.
    /// When `mappings` is `None`, snapshots the current `model_mappings`,
    /// `tier_routes`, and `model_overrides` tables.
    pub fn save_model_map_profile(
        &self,
        name: &str,
        description: &str,
        mappings: Option<&ModelMappings>,
    ) -> Result<()> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "model_map_profile".into(),
                msg: "profile name cannot be empty".into(),
            });
        }
        let (snapshot, bundle_json) = match mappings {
            Some(m) => (m.clone(), None),
            None => {
                let m = self.get_model_mappings()?;
                let bundle = crate::models::ModelMapProfileBundle {
                    tier_routes: self.list_tier_routes(None)?,
                    model_overrides: self.list_model_overrides(None)?,
                };
                (m, Some(serde_json::to_string(&bundle)?))
            }
        };
        let json = serde_json::to_string(&snapshot)?;
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        self.conn().execute(
            "INSERT INTO model_map_profiles (name, description, mappings_json, bundle_json, is_active, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(name) DO UPDATE SET
                description = excluded.description,
                mappings_json = excluded.mappings_json,
                bundle_json = excluded.bundle_json,
                updated_at = excluded.updated_at",
            params![trimmed, description.trim(), json, bundle_json, now],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Switch to a saved model map profile, applying its rules (and optional
    /// `tier_routes` / `model_overrides` bundle) and marking it active.
    pub fn switch_model_map_profile(&self, name: &str, replace: bool) -> Result<usize> {
        let trimmed = name.trim();
        let profile =
            self.get_model_map_profile(trimmed)?
                .ok_or_else(|| CoreError::ConfigParse {
                    path: "model_map_profile".into(),
                    msg: format!("profile '{trimmed}' not found"),
                })?;
        let mut entries = Vec::new();
        for (alias, prov_map) in &profile.mappings {
            for (prov, upstream) in prov_map {
                entries.push((alias.clone(), prov.clone(), upstream.clone()));
            }
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if replace {
            tx.execute("DELETE FROM model_mappings", [])?;
        }
        let mut count = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO model_mappings (client_model, provider_id, upstream_model)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(client_model, provider_id) DO UPDATE SET upstream_model = excluded.upstream_model",
            )?;
            for (a, p, u) in &entries {
                stmt.execute(params![a, p, u])?;
                count += 1;
            }
        }
        if let Some(bundle) = &profile.bundle {
            if replace {
                tx.execute("DELETE FROM tier_routes", [])?;
                tx.execute("DELETE FROM model_overrides", [])?;
            }
            {
                let mut tier_stmt = tx.prepare(
                    "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(tool, tier, provider_id) DO UPDATE SET
                        upstream_model = excluded.upstream_model,
                        priority = excluded.priority,
                        weight = excluded.weight,
                        source = excluded.source,
                        updated_at = excluded.updated_at",
                )?;
                for r in &bundle.tier_routes {
                    tier_stmt.execute(params![
                        r.tool,
                        r.tier.as_str(),
                        r.provider_id,
                        r.upstream_model,
                        r.priority.map(|p| p as i64),
                        r.weight.map(|w| w as i64),
                        r.source.as_str(),
                        r.updated_at,
                    ])?;
                }
            }
            {
                let mut ov_stmt = tx.prepare(
                    "INSERT INTO model_overrides (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(tool, client_model, provider_id) DO UPDATE SET
                        upstream_model = excluded.upstream_model,
                        priority = excluded.priority,
                        source = excluded.source,
                        updated_at = excluded.updated_at",
                )?;
                for r in &bundle.model_overrides {
                    ov_stmt.execute(params![
                        r.tool,
                        r.client_model,
                        r.provider_id,
                        r.upstream_model,
                        r.priority.map(|p| p as i64),
                        r.source.as_str(),
                        r.updated_at,
                    ])?;
                }
            }
        }
        tx.execute("UPDATE model_map_profiles SET is_active = 0", [])?;
        tx.execute(
            "UPDATE model_map_profiles SET is_active = 1 WHERE name = ?1",
            params![trimmed],
        )?;
        tx.commit()?;
        self.bump_routing_gen();
        Ok(count)
    }

    /// Delete a saved model map profile by name and revoke any tokens bound to it.
    pub fn delete_model_map_profile(&self, name: &str) -> Result<bool> {
        let trimmed = name.trim();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let affected = tx.execute(
            "DELETE FROM model_map_profiles WHERE name = ?1",
            params![trimmed],
        )?;
        tx.execute(
            "DELETE FROM profile_tokens WHERE profile = ?1",
            params![trimmed],
        )?;
        tx.commit()?;
        if affected > 0 {
            self.bump_routing_gen();
        }
        Ok(affected > 0)
    }
}
