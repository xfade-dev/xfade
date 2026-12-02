use super::*;

impl Database {
    /// Clear the route set and the cached aggregated model→route map without
    /// touching the independent toggles (`smart_enabled`, `failover_4xx`,
    /// `models_merge`, `handover_auto_inject`).
    pub fn clear_routes(&self) -> Result<()> {
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        self.conn().execute(
            "UPDATE proxy_state
             SET routes = '[]', model_override = NULL, route_models = '{}',
                 model_routes = '{}', updated_at = ?1
             WHERE id = 1",
            params![now],
        )?;
        self.bump_routing_gen();
        Ok(())
    }

    /// Per-provider model overrides (`--route-model id=model`). NULL/empty/
    /// malformed JSON reads as an empty map (pre-migration rows included).
    pub fn get_route_models(&self) -> Result<BTreeMap<String, String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT route_models FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => {
                let s: Option<String> = row.get(0)?;
                Ok(match s {
                    Some(s) if !s.is_empty() => serde_json::from_str(&s).unwrap_or_default(),
                    _ => BTreeMap::new(),
                })
            }
            None => Ok(BTreeMap::new()),
        }
    }

    /// Whether qualifying 4xx responses should trigger failover. Default off.
    /// Read on every request so `xfade proxy failover-4xx on/off` takes
    /// effect on a running daemon immediately.
    pub fn get_failover_4xx(&self) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT failover_4xx FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, i64>(0)? != 0),
            None => Ok(false),
        }
    }

    /// Full upsert into `proxy_state` that updates only `column` on conflict.
    /// `routes`/`updated_at` are NOT NULL without defaults, so a partial
    /// INSERT OR IGNORE would be silently swallowed by the conflict clause;
    /// the literal defaults satisfy them while the conflict clause touches
    /// only the one column, leaving routes and the other toggles intact.
    /// `column` is always an internal constant, never user input.
    fn upsert_proxy_state_column<V: rusqlite::ToSql>(
        &self,
        column: &'static str,
        value: V,
    ) -> Result<()> {
        let now =
            OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|e| CoreError::ConfigParse {
                    path: "time".into(),
                    msg: e.to_string(),
                })?;
        let sql = format!(
            "INSERT INTO proxy_state (id, routes, model_override, target_protocol, updated_at, {column})
             VALUES (1, '[]', NULL, 'chat', ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET {column} = excluded.{column}"
        );
        self.conn().execute(&sql, params![now, value])?;
        self.bump_routing_gen();
        Ok(())
    }

    pub fn set_failover_4xx(&self, on: bool) -> Result<()> {
        self.upsert_proxy_state_column("failover_4xx", on as i64)
    }

    /// Whether the Smart Fader (intent-based tiered routing) is enabled.
    /// Read on every request so `xfade proxy smart on/off` takes effect on
    /// a running daemon immediately.
    pub fn smart_enabled(&self) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT smart_enabled FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, i64>(0)? != 0),
            None => Ok(false),
        }
    }

    pub fn set_smart_enabled(&self, on: bool) -> Result<()> {
        self.upsert_proxy_state_column("smart_enabled", on as i64)
    }

    /// Whether `/v1/models` aggregates every configured route's catalog and
    /// POSTs are pinned by a client-selected model id. Default off; read on
    /// every request so `xfade proxy models-merge on/off` takes effect on a
    /// running daemon immediately.
    pub fn models_merge_enabled(&self) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT models_merge FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, i64>(0)? != 0),
            None => Ok(false),
        }
    }

    pub fn set_models_merge_enabled(&self, on: bool) -> Result<()> {
        self.upsert_proxy_state_column("models_merge", on as i64)
    }

    /// Whether the proxy executes Tier Routing v2 matrices authoritatively (`1`, default)
    /// or falls back to 0.16.1 legacy routing (`0`). Read per-request / via cache.
    pub fn routing_v2_exec_enabled(&self) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT routing_v2_exec FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, i64>(0)? != 0),
            None => Ok(true),
        }
    }

    pub fn set_routing_v2_exec_enabled(&self, on: bool) -> Result<()> {
        self.upsert_proxy_state_column("routing_v2_exec", on as i64)
    }

    /// Whether the proxy transparently injects pending session-handover
    /// context into the next upstream request (L3). Default off; read on
    /// every request so `xfade proxy handover-inject on/off` takes effect
    /// on a running daemon immediately.
    pub fn handover_auto_inject_enabled(&self) -> Result<bool> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT handover_auto_inject FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, i64>(0)? != 0),
            None => Ok(false),
        }
    }

    pub fn set_handover_auto_inject_enabled(&self, on: bool) -> Result<()> {
        self.upsert_proxy_state_column("handover_auto_inject", on as i64)
    }

    /// Cached `model → owning route` map built by the aggregated `/v1/models`.
    /// NULL/empty/malformed JSON reads as an empty map (pre-migration rows
    /// included), so an unbuilt map simply means "no pinning available".
    pub fn get_model_routes(&self) -> Result<ModelRoutes> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT model_routes FROM proxy_state WHERE id = 1")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => {
                let s: Option<String> = row.get(0)?;
                Ok(match s {
                    Some(s) if !s.is_empty() => serde_json::from_str(&s).unwrap_or_default(),
                    _ => ModelRoutes::new(),
                })
            }
            None => Ok(ModelRoutes::new()),
        }
    }

    /// Reverse-look-up a client-selected model id in the cached aggregated
    /// catalog map, returning the owning route + real upstream model id.
    pub fn model_route_for(&self, model: &str) -> Result<Option<ModelRoute>> {
        Ok(self.get_model_routes()?.get(model).cloned())
    }

    pub fn set_model_routes(&self, map: &ModelRoutes) -> Result<()> {
        self.upsert_proxy_state_column("model_routes", serde_json::to_string(map)?)
    }
}
