use super::*;

impl Database {
    /// Set proxy routes (primary→fallback order) + model override + target protocol.
    /// A changed route set invalidates the cached aggregated model→route map,
    /// so the conflict clause also resets `model_routes`; the independent
    /// toggles (`smart_enabled`, `failover_4xx`, `models_merge`,
    /// `handover_auto_inject`) are preserved.
    /// Kept as the legacy three-arg writer (GUI + tests): its column-scoped
    /// upsert never touches those toggles.
    pub fn set_routes(
        &self,
        routes: &[String],
        model_override: Option<&str>,
        target_protocol: &str,
    ) -> Result<()> {
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        self.conn().execute(
            "INSERT INTO proxy_state (id, routes, model_override, target_protocol, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET
                routes = excluded.routes,
                model_override = excluded.model_override,
                target_protocol = excluded.target_protocol,
                model_routes = '{}',
                updated_at = excluded.updated_at",
            params![
                serde_json::to_string(routes)?,
                model_override,
                target_protocol,
                now
            ],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Set proxy routes together with a per-provider model map
    /// (`--route-model id=model`). Kept separate from the legacy three-arg
    /// `set_routes` (GUI + tests). Both route writers clear the cached
    /// `model_routes` map because a changed route set makes it stale; both
    /// leave the independent toggles (`smart_enabled`, `failover_4xx`,
    /// `models_merge`, `handover_auto_inject`) intact, so `proxy use`
    /// never resets them.
    pub fn set_routes_with_models(
        &self,
        routes: &[String],
        model_override: Option<&str>,
        target_protocol: &str,
        route_models: &BTreeMap<String, String>,
    ) -> Result<()> {
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        self.conn().execute(
            "INSERT INTO proxy_state (id, routes, model_override, target_protocol, route_models, model_routes, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, '{}', ?5)
             ON CONFLICT (id) DO UPDATE SET
                routes = excluded.routes,
                model_override = excluded.model_override,
                target_protocol = excluded.target_protocol,
                route_models = excluded.route_models,
                model_routes = excluded.model_routes,
                updated_at = excluded.updated_at",
            params![
                serde_json::to_string(routes)?,
                model_override,
                target_protocol,
                serde_json::to_string(route_models)?,
                now
            ],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Read proxy routes and associated config; returns None if not set.
    /// An empty route set (post-`clear_routes`) also reads as None: "no
    /// usable routes" is a single representation for all consumers.
    /// Returns (routes, model_override, target_protocol).
    pub fn get_routes(&self) -> Result<Option<RoutesConfig>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT routes, model_override, target_protocol FROM proxy_state WHERE id = 1",
        )?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => {
                let s: String = row.get(0)?;
                let routes: Vec<String> = serde_json::from_str(&s)?;
                if routes.is_empty() {
                    return Ok(None);
                }
                let model_override: Option<String> = row.get(1)?;
                let target_protocol: String = row.get(2)?;
                Ok(Some((routes, model_override, target_protocol)))
            }
            None => Ok(None),
        }
    }

    pub fn set_tool_routes(
        &self,
        tool: &str,
        routes: &[String],
        model_override: Option<&str>,
        target_protocol: &str,
    ) -> Result<()> {
        let conn = self.conn();
        let routes_json = serde_json::to_string(routes)?;
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO tool_routes (tool, routes, model_override, target_protocol, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(tool) DO UPDATE SET
                routes = excluded.routes,
                model_override = excluded.model_override,
                target_protocol = excluded.target_protocol,
                updated_at = excluded.updated_at",
            params![tool, routes_json, model_override, target_protocol, now],
        )?;
        // A changed tool route set invalidates the cached aggregated model→route map
        // so switching active provider cannot be overridden by a stale pin to the old route.
        tx.execute(
            "UPDATE proxy_state SET model_routes = '{}' WHERE id = 1",
            [],
        )?;
        tx.commit()?;
        self.bump_routing_gen();
        Ok(())
    }

    pub fn get_tool_routes(&self, tool: &str) -> Result<Option<RoutesConfig>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT routes, model_override, target_protocol FROM tool_routes WHERE tool = ?1",
        )?;
        let mut rows = stmt.query(params![tool])?;
        match rows.next()? {
            Some(row) => {
                let s: String = row.get(0)?;
                let routes: Vec<String> = serde_json::from_str(&s)?;
                if routes.is_empty() {
                    return Ok(None);
                }
                let model_override: Option<String> = row.get(1)?;
                let target_protocol: String = row.get(2)?;
                Ok(Some((routes, model_override, target_protocol)))
            }
            None => Ok(None),
        }
    }

    pub fn is_tool_direct(&self, tool: &str) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT routes FROM tool_routes WHERE tool = ?1")?;
        let mut rows = stmt.query(params![tool])?;
        match rows.next()? {
            Some(row) => {
                let s: String = row.get(0)?;
                let routes: Vec<String> = serde_json::from_str(&s)?;
                Ok(routes.is_empty())
            }
            None => Ok(false),
        }
    }
}
