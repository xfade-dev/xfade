use std::collections::{BTreeMap, HashMap, HashSet};

use crate::error::Result;
use crate::model_alias::Tier;
use crate::models::{ModelMapProfile, Provider, ToolKind};
use crate::store::db::{
    Database, ModelOverrideRow, ModelRoute, ModelRoutes, ProviderModelMap, RoutesConfig,
    TierRouteRow,
};

/// Immutable snapshot of all routing tables and proxy toggles.
/// Invalidated via `(PRAGMA data_version, Database::routing_gen())`.
#[derive(Debug, Clone, Default)]
pub struct RoutingState {
    pub generation: (i64, u64),
    pub tier_routes: HashMap<(String, Tier), Vec<TierRouteRow>>,
    pub overrides: HashMap<(String, String), Vec<ModelOverrideRow>>,
    pub catalog: HashSet<(String, String)>,
    pub providers: Vec<Provider>,
    pub tool_routes: HashMap<String, RoutesConfig>,
    pub global_routes: Option<RoutesConfig>,
    pub route_models: BTreeMap<String, String>,
    pub legacy_model_mappings: BTreeMap<String, ProviderModelMap>,
    pub model_routes: ModelRoutes,
    pub profiles: HashMap<String, ModelMapProfile>,
    pub smart_enabled: bool,
    pub failover_4xx: bool,
    pub models_merge: bool,
    pub routing_v2_exec: bool,
}

impl RoutingState {
    /// Sentinel empty state used only if initial DB load fails; its generation
    /// forces `ProxyService::routing_state()` to retry loading on the next request.
    pub fn empty() -> Self {
        Self {
            generation: (-1, u64::MAX),
            ..Self::default()
        }
    }

    pub fn load(db: &Database) -> Result<Self> {
        let data_version = db.data_version().unwrap_or(0);
        let routing_gen = db.routing_gen();

        let mut tier_routes: HashMap<(String, Tier), Vec<TierRouteRow>> = HashMap::new();
        for row in db.list_tier_routes(None)? {
            tier_routes
                .entry((row.tool.clone(), row.tier))
                .or_default()
                .push(row);
        }

        let mut overrides: HashMap<(String, String), Vec<ModelOverrideRow>> = HashMap::new();
        for row in db.list_model_overrides(None)? {
            overrides
                .entry((row.tool.clone(), row.client_model.clone()))
                .or_default()
                .push(row);
        }

        let catalog: HashSet<(String, String)> = db
            .list_provider_catalog(None)?
            .into_iter()
            .map(|r| (r.provider_id, r.model_id))
            .collect();

        let providers = db.list(None)?;

        let mut tool_routes = HashMap::new();
        for kind in ToolKind::ALL {
            let t = kind.as_str();
            if let Ok(Some(cfg)) = db.get_tool_routes(t) {
                tool_routes.insert(t.to_string(), cfg);
            }
        }

        let global_routes = db.get_routes().ok().flatten();
        let route_models = db.get_route_models().unwrap_or_default();
        let legacy_model_mappings = db.get_model_mappings().unwrap_or_default();
        let model_routes = db.get_model_routes().unwrap_or_default();
        let profiles: HashMap<String, ModelMapProfile> = db
            .list_model_map_profiles()
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.name.clone(), p))
            .collect();
        let smart_enabled = db.smart_enabled().unwrap_or(false);
        let failover_4xx = db.get_failover_4xx().unwrap_or(false);
        let models_merge = db.models_merge_enabled().unwrap_or(false);
        let routing_v2_exec = db.routing_v2_exec_enabled().unwrap_or(true);

        Ok(Self {
            generation: (data_version, routing_gen),
            tier_routes,
            overrides,
            catalog,
            providers,
            tool_routes,
            global_routes,
            route_models,
            legacy_model_mappings,
            model_routes,
            profiles,
            smart_enabled,
            failover_4xx,
            models_merge,
            routing_v2_exec,
        })
    }

    pub fn effective_routes_for_tool(&self, tool: Option<ToolKind>) -> Option<&RoutesConfig> {
        if let Some(t) = tool {
            if let Some(cfg) = self.tool_routes.get(t.as_str()) {
                if !cfg.0.is_empty() {
                    return Some(cfg);
                }
            }
        }
        self.global_routes.as_ref().filter(|cfg| !cfg.0.is_empty())
    }

    pub fn model_route_for(&self, model: &str) -> Option<&ModelRoute> {
        self.model_routes.get(model)
    }

    /// Return a request-scoped overlay of this [`RoutingState`] with the named
    /// profile's `mappings` (and optional `tier_routes` / `model_overrides` bundle)
    /// applied. Never mutates `self` or SQLite.
    pub fn with_profile_override(&self, name: &str) -> Option<RoutingState> {
        let profile = self.profiles.get(name.trim())?;
        let mut overlaid = self.clone();
        overlaid.legacy_model_mappings = profile.mappings.clone();
        if let Some(bundle) = &profile.bundle {
            let mut tier_routes: HashMap<(String, Tier), Vec<TierRouteRow>> = HashMap::new();
            for row in &bundle.tier_routes {
                tier_routes
                    .entry((row.tool.clone(), row.tier))
                    .or_default()
                    .push(row.clone());
            }
            let mut overrides: HashMap<(String, String), Vec<ModelOverrideRow>> = HashMap::new();
            for row in &bundle.model_overrides {
                overrides
                    .entry((row.tool.clone(), row.client_model.clone()))
                    .or_default()
                    .push(row.clone());
            }
            overlaid.tier_routes = tier_routes;
            overlaid.overrides = overrides;
        }
        Some(overlaid)
    }

    /// Resolve a default model alias/selector for bare `combo/<profile>` requests
    /// that omit `:<model>`. Tier rows return the canonical tier selector
    /// (`flagship`/`balanced`/`fast`/`aux`) rather than `upstream_model`, so
    /// re-normalization always preserves the selected tier instead of
    /// re-classifying a smaller upstream model name into the wrong tier.
    pub fn default_model_for_profile(
        &self,
        name: &str,
        client_tool: Option<ToolKind>,
    ) -> Option<String> {
        let profile = self.profiles.get(name.trim())?;
        if let Some(first_alias) = profile.mappings.keys().next() {
            return Some(first_alias.clone());
        }
        if let Some(bundle) = &profile.bundle {
            if let Some(ov) = client_tool
                .and_then(|t| bundle.model_overrides.iter().find(|r| r.tool == t.as_str()))
                .or_else(|| bundle.model_overrides.iter().find(|r| r.tool == "*"))
                .or_else(|| bundle.model_overrides.first())
            {
                return Some(ov.client_model.clone());
            }
            for tier in [Tier::Flagship, Tier::Balanced, Tier::Fast, Tier::Aux] {
                let matched = client_tool.is_some_and(|t| {
                    bundle
                        .tier_routes
                        .iter()
                        .any(|r| r.tool == t.as_str() && r.tier == tier)
                }) || bundle
                    .tier_routes
                    .iter()
                    .any(|r| r.tool == "*" && r.tier == tier)
                    || bundle.tier_routes.iter().any(|r| r.tier == tier);
                if matched {
                    return Some(tier.as_str().to_string());
                }
            }
        }
        None
    }

    pub fn get_overrides(&self, tool: &str, client_model: &str) -> &[ModelOverrideRow] {
        self.overrides
            .get(&(tool.trim().to_string(), client_model.trim().to_string()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn get_tier_routes(&self, tool: &str, tier: Tier) -> &[TierRouteRow] {
        self.tier_routes
            .get(&(tool.trim().to_string(), tier))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_alias::RouteSource;
    use std::collections::BTreeMap;

    #[test]
    fn every_routing_write_bumps_generation() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("gen.db")).unwrap();
        let mut prev = db.routing_gen();

        let assert_bumped = |prev: &mut u64, label: &str| {
            let cur = db.routing_gen();
            assert!(
                cur > *prev,
                "{label} did not bump routing_gen ({prev} -> {cur})"
            );
            *prev = cur;
        };

        let p = Provider::new("p1", ToolKind::ClaudeCode, Some("https://gw/v1".into()));
        db.upsert(&p).unwrap();
        assert_bumped(&mut prev, "upsert provider");

        db.set_active(ToolKind::ClaudeCode, "p1").unwrap();
        assert_bumped(&mut prev, "set_active");

        db.set_routes(&["p1".into()], None, "chat").unwrap();
        assert_bumped(&mut prev, "set_routes");

        db.set_routes_with_models(&["p1".into()], None, "chat", &BTreeMap::new())
            .unwrap();
        assert_bumped(&mut prev, "set_routes_with_models");

        db.set_tool_routes("claude", &["p1".into()], None, "chat")
            .unwrap();
        assert_bumped(&mut prev, "set_tool_routes");

        db.clear_routes().unwrap();
        assert_bumped(&mut prev, "clear_routes");

        db.set_failover_4xx(true).unwrap();
        assert_bumped(&mut prev, "set_failover_4xx");

        db.set_smart_enabled(true).unwrap();
        assert_bumped(&mut prev, "set_smart_enabled");

        db.set_models_merge_enabled(true).unwrap();
        assert_bumped(&mut prev, "set_models_merge_enabled");

        db.set_routing_v2_exec_enabled(false).unwrap();
        assert_bumped(&mut prev, "set_routing_v2_exec_enabled");

        db.set_handover_auto_inject_enabled(true).unwrap();
        assert_bumped(&mut prev, "set_handover_auto_inject_enabled");

        db.set_model_routes(&BTreeMap::new()).unwrap();
        assert_bumped(&mut prev, "set_model_routes");

        db.set_model_mapping("sonnet", "p1", "claude-sonnet-5")
            .unwrap();
        assert_bumped(&mut prev, "set_model_mapping");

        db.set_model_mappings_batch("opus", &[("p1".into(), "claude-opus-5".into())])
            .unwrap();
        assert_bumped(&mut prev, "set_model_mappings_batch");

        db.remove_model_mapping("opus", None).unwrap();
        assert_bumped(&mut prev, "remove_model_mapping");

        db.clear_model_mappings().unwrap();
        assert_bumped(&mut prev, "clear_model_mappings");

        db.apply_model_mappings_batch(
            &[("haiku".into(), "p1".into(), "claude-haiku-5".into())],
            false,
        )
        .unwrap();
        assert_bumped(&mut prev, "apply_model_mappings_batch");

        db.upsert_tier_route(
            "claude",
            Tier::Balanced,
            "p1",
            "claude-sonnet-5",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
        assert_bumped(&mut prev, "upsert_tier_route");

        db.delete_tier_route("claude", Tier::Balanced, "p1")
            .unwrap();
        assert_bumped(&mut prev, "delete_tier_route");

        db.upsert_model_override(
            "claude",
            "sonnet",
            "p1",
            "claude-sonnet-5",
            None,
            RouteSource::Manual,
        )
        .unwrap();
        assert_bumped(&mut prev, "upsert_model_override");

        db.delete_model_override("claude", "sonnet", "p1").unwrap();
        assert_bumped(&mut prev, "delete_model_override");

        db.upsert_provider_catalog_batch("p1", &["claude-sonnet-5".into()])
            .unwrap();
        assert_bumped(&mut prev, "upsert_provider_catalog_batch");

        db.delete(ToolKind::ClaudeCode, "p1").unwrap();
        assert_bumped(&mut prev, "delete provider");
    }

    #[test]
    fn cross_connection_write_changes_data_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cross.db");
        let db1 = Database::open(&path).unwrap();
        let db2 = Database::open(&path).unwrap();

        let v_before = db1.data_version().unwrap();
        db2.upsert_tier_route(
            "claude",
            Tier::Balanced,
            "p1",
            "claude-sonnet-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();
        let v_after = db1.data_version().unwrap();
        assert_ne!(v_before, v_after);
    }
}
