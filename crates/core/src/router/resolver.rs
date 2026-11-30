use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model_alias::{
    classify_for_migration, normalize_model, MigrationPlacement, NormalizedModel, RouteSource, Tier,
};
use crate::router::state::RoutingState;
use crate::store::db::Database;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MatchLayer {
    ExactOverride,
    NormalizedOverride,
    Tier {
        tier: Tier,
        fallback_global_tool: bool,
    },
    Passthrough,
}

impl MatchLayer {
    pub fn label(&self) -> &'static str {
        match self {
            Self::ExactOverride => "exact_override",
            Self::NormalizedOverride => "normalized_override",
            Self::Tier { .. } => "tier",
            Self::Passthrough => "passthrough",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteCandidate {
    pub provider_id: String,
    pub upstream_model: String,
    pub effective_priority: i32,
    pub source: RouteSource,
    #[serde(default)]
    pub circuit_open: Option<bool>,
    pub in_catalog: bool,
    #[serde(default)]
    pub from_global_tool: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplainStage {
    Normalize,
    OverrideLookup,
    TierLookup,
    HealthSort,
    ContextHold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainStep {
    pub stage: ExplainStage,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedRoute {
    pub tool: String,
    pub normalized: NormalizedModel,
    pub matched_layer: MatchLayer,
    pub candidates: Vec<RouteCandidate>,
    pub sticky_locked: bool,
    pub trace: Vec<ExplainStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRequestContext {
    pub tool: String,
    pub raw_model: String,
    pub session_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedundantOverride {
    pub tool: String,
    pub client_model: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub covered_by_tier: Tier,
}

pub trait RouteResolver: Send + Sync {
    fn resolve(&self, ctx: &RouteRequestContext) -> Result<ResolvedRoute>;
    fn detect_redundant_overrides(&self, tool: &str) -> Result<Vec<RedundantOverride>>;
}

/// SQLite-backed Tier Routing v2 resolver with `tool_routes` ordering,
/// circuit-breaker awareness, catalog membership check, and `ContextHold`.
pub struct DbRouteResolver {
    state: Arc<RoutingState>,
    tool_route_order: Vec<String>,
    open_circuits: Option<HashSet<String>>,
}

impl DbRouteResolver {
    pub fn from_state(
        state: Arc<RoutingState>,
        tool_route_order: Vec<String>,
        open_circuits: Option<HashSet<String>>,
    ) -> Self {
        Self {
            state,
            tool_route_order,
            open_circuits,
        }
    }

    pub fn new(
        db: Arc<Database>,
        tool_route_order: Vec<String>,
        open_circuits: HashSet<String>,
    ) -> Self {
        Self::new_with_runtime(db, tool_route_order, Some(open_circuits))
    }

    pub fn new_with_runtime(
        db: Arc<Database>,
        tool_route_order: Vec<String>,
        open_circuits: Option<HashSet<String>>,
    ) -> Self {
        let state = Arc::new(RoutingState::load(&db).expect("RoutingState::load should succeed"));
        Self::from_state(state, tool_route_order, open_circuits)
    }

    fn provider_order_priority(&self, provider_id: &str, row_priority: Option<i32>) -> i32 {
        if let Some(p) = row_priority {
            return p;
        }
        if let Some(pos) = self
            .tool_route_order
            .iter()
            .position(|id| id == provider_id)
        {
            10_000 + pos as i32
        } else {
            20_000
        }
    }

    fn sort_candidates(&self, candidates: &mut [RouteCandidate]) {
        candidates.sort_by(|a, b| {
            a.circuit_open
                .unwrap_or(false)
                .cmp(&b.circuit_open.unwrap_or(false))
                .then_with(|| a.effective_priority.cmp(&b.effective_priority))
                .then_with(|| a.provider_id.cmp(&b.provider_id))
        });
    }

    fn catalog_set(&self) -> &HashSet<(String, String)> {
        &self.state.catalog
    }
}

fn is_compatible_global_tier_target(tool: &str, upstream_model: &str) -> bool {
    let m = upstream_model.trim().to_ascii_lowercase();
    let bare = m.rsplit('/').next().unwrap_or(&m);
    match tool.trim().to_ascii_lowercase().as_str() {
        "codex" => {
            bare.starts_with("gpt")
                || bare.starts_with("o1")
                || bare.starts_with("o3")
                || bare.starts_with("o4")
                || bare.contains("codex")
        }
        "agy" => bare.starts_with("gemini"),
        "claude" | "claude-code" | "opencode" | "open-code" | "omp" | "oh-my-pi" | "aider"
        | "cline" | "pi" | "openclaw" | "open-claw" => bare.starts_with("claude"),
        _ => true,
    }
}

/// Legacy alias tool id stored in the DB before canonical names (`claude` / `opencode`, …).
pub(crate) fn alternate_tool_alias(tool: &str) -> Option<&'static str> {
    tool_alias_pair(tool).1
}

fn tool_alias_pair(tool: &str) -> (&str, Option<&'static str>) {
    match tool.trim().to_ascii_lowercase().as_str() {
        "claude" => (tool, Some("claude-code")),
        "claude-code" => (tool, Some("claude")),
        "opencode" => (tool, Some("open-code")),
        "open-code" => (tool, Some("opencode")),
        "omp" => (tool, Some("oh-my-pi")),
        "oh-my-pi" => (tool, Some("omp")),
        "openclaw" => (tool, Some("open-claw")),
        "open-claw" => (tool, Some("openclaw")),
        _ => (tool, None),
    }
}

impl RouteResolver for DbRouteResolver {
    fn resolve(&self, ctx: &RouteRequestContext) -> Result<ResolvedRoute> {
        let tool = ctx.tool.trim();
        let norm = normalize_model(tool, &ctx.raw_model);
        let mut trace = vec![ExplainStep {
            stage: ExplainStage::Normalize,
            detail: format!(
                "raw='{}' -> canonical='{}', min_context={:?}, tier={:?}",
                norm.raw, norm.canonical, norm.min_context, norm.inferred_tier
            ),
        }];

        let catalog = self.catalog_set();
        let mut matched_layer = MatchLayer::Passthrough;
        let mut candidates: Vec<RouteCandidate> = Vec::new();

        // 1. Exact override (tool -> '*')
        let mut exact_rows = self.state.get_overrides(tool, &norm.raw).to_vec();
        if exact_rows.is_empty() && tool != "*" {
            exact_rows = self.state.get_overrides("*", &norm.raw).to_vec();
        }
        if !exact_rows.is_empty() {
            matched_layer = MatchLayer::ExactOverride;
            for r in exact_rows {
                let eff = self.provider_order_priority(&r.provider_id, r.priority);
                let in_cat = catalog.contains(&(r.provider_id.clone(), r.upstream_model.clone()));
                candidates.push(RouteCandidate {
                    circuit_open: self
                        .open_circuits
                        .as_ref()
                        .map(|s| s.contains(&r.provider_id)),
                    provider_id: r.provider_id,
                    upstream_model: r.upstream_model,
                    effective_priority: eff,
                    source: r.source,
                    in_catalog: in_cat,
                    from_global_tool: r.tool == "*",
                });
            }
            trace.push(ExplainStep {
                stage: ExplainStage::OverrideLookup,
                detail: format!("hit exact override ({} candidate(s))", candidates.len()),
            });
        }

        // 2. Normalized override (tool -> '*')
        if candidates.is_empty() && !norm.canonical.is_empty() && norm.canonical != norm.raw {
            let mut norm_rows = self.state.get_overrides(tool, &norm.canonical).to_vec();
            if norm_rows.is_empty() && tool != "*" {
                norm_rows = self.state.get_overrides("*", &norm.canonical).to_vec();
            }
            if !norm_rows.is_empty() {
                matched_layer = MatchLayer::NormalizedOverride;
                for r in norm_rows {
                    let eff = self.provider_order_priority(&r.provider_id, r.priority);
                    let in_cat =
                        catalog.contains(&(r.provider_id.clone(), r.upstream_model.clone()));
                    candidates.push(RouteCandidate {
                        circuit_open: self
                            .open_circuits
                            .as_ref()
                            .map(|s| s.contains(&r.provider_id)),
                        provider_id: r.provider_id,
                        upstream_model: r.upstream_model,
                        effective_priority: eff,
                        source: r.source,
                        in_catalog: in_cat,
                        from_global_tool: r.tool == "*",
                    });
                }
                trace.push(ExplainStep {
                    stage: ExplainStage::OverrideLookup,
                    detail: format!(
                        "hit normalized override '{}' ({} candidate(s))",
                        norm.canonical,
                        candidates.len()
                    ),
                });
            }
        }

        // 3. Tier matrix (tool -> alias -> '*')
        if candidates.is_empty() {
            if let Some(tier) = norm.inferred_tier {
                let mut fallback_global = false;
                let (primary_tool, alt_tool) = tool_alias_pair(tool);
                let mut rows = self.state.get_tier_routes(primary_tool, tier).to_vec();
                if rows.is_empty() {
                    if let Some(alt) = alt_tool {
                        rows = self.state.get_tier_routes(alt, tier).to_vec();
                    }
                }
                if rows.is_empty() && tool != "*" {
                    rows = self
                        .state
                        .get_tier_routes("*", tier)
                        .iter()
                        .filter(|r| is_compatible_global_tier_target(tool, &r.upstream_model))
                        .cloned()
                        .collect();
                    if !rows.is_empty() {
                        fallback_global = true;
                    }
                }
                if !rows.is_empty() {
                    matched_layer = MatchLayer::Tier {
                        tier,
                        fallback_global_tool: fallback_global,
                    };
                    for r in rows {
                        let eff = self.provider_order_priority(&r.provider_id, r.priority);
                        let in_cat =
                            catalog.contains(&(r.provider_id.clone(), r.upstream_model.clone()));
                        candidates.push(RouteCandidate {
                            circuit_open: self
                                .open_circuits
                                .as_ref()
                                .map(|s| s.contains(&r.provider_id)),
                            provider_id: r.provider_id,
                            upstream_model: r.upstream_model,
                            effective_priority: eff,
                            source: r.source,
                            in_catalog: in_cat,
                            from_global_tool: fallback_global,
                        });
                    }
                    trace.push(ExplainStep {
                        stage: ExplainStage::TierLookup,
                        detail: format!(
                            "hit tier {:?} (global_fallback={}, {} candidate(s))",
                            tier,
                            fallback_global,
                            candidates.len()
                        ),
                    });
                } else {
                    trace.push(ExplainStep {
                        stage: ExplainStage::TierLookup,
                        detail: format!("tier {:?} has no configured cells", tier),
                    });
                }
            }
        }

        // 4. Sort candidates by health + effective_priority
        self.sort_candidates(&mut candidates);
        if !candidates.is_empty() {
            trace.push(ExplainStep {
                stage: ExplainStage::HealthSort,
                detail: format!(
                    "ordered {} candidate(s); primary='{}'",
                    candidates.len(),
                    candidates[0].provider_id
                ),
            });
        }

        Ok(ResolvedRoute {
            tool: tool.to_string(),
            normalized: norm,
            matched_layer,
            candidates,
            sticky_locked: false,
            trace,
        })
    }

    fn detect_redundant_overrides(&self, tool: &str) -> Result<Vec<RedundantOverride>> {
        let mut overrides: Vec<crate::store::db::ModelOverrideRow> = self
            .state
            .overrides
            .iter()
            .filter(|((t, _), _)| t == tool || (tool != "*" && t == "*"))
            .flat_map(|(_, rows)| rows.iter().cloned())
            .collect();
        overrides.sort_by(|a, b| a.client_model.cmp(&b.client_model));

        let mut tier_map: HashMap<(Tier, String), String> = HashMap::new();
        for ((t, _), rows) in &self.state.tier_routes {
            if t == "*" {
                for r in rows {
                    tier_map.insert((r.tier, r.provider_id.clone()), r.upstream_model.clone());
                }
            }
        }
        if tool != "*" {
            for ((t, _), rows) in &self.state.tier_routes {
                if t == tool {
                    for r in rows {
                        tier_map.insert((r.tier, r.provider_id.clone()), r.upstream_model.clone());
                    }
                }
            }
        }

        let mut redundant = Vec::new();
        for ov in overrides {
            if let MigrationPlacement::MigrateToTier(tier) =
                classify_for_migration(tool, &ov.client_model)
            {
                if let Some(tier_upstream) = tier_map.get(&(tier, ov.provider_id.clone())) {
                    if tier_upstream == &ov.upstream_model {
                        redundant.push(RedundantOverride {
                            tool: ov.tool,
                            client_model: ov.client_model,
                            provider_id: ov.provider_id,
                            upstream_model: ov.upstream_model,
                            covered_by_tier: tier,
                        });
                    }
                }
            }
        }
        Ok(redundant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_respects_priority_circuit_and_context_hold() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("r.db")).unwrap());
        db.upsert_tier_route(
            "claude-code",
            Tier::Balanced,
            "devops",
            "claude-sonnet-5-5",
            None,
            None,
            RouteSource::Preset,
        )
        .unwrap();
        db.upsert_tier_route(
            "claude-code",
            Tier::Balanced,
            "openrouter",
            "anthropic/claude-sonnet-5-5",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

        let resolver = DbRouteResolver::new(
            db.clone(),
            vec!["devops".into(), "openrouter".into()],
            HashSet::new(),
        );
        let res = resolver
            .resolve(&RouteRequestContext {
                tool: "claude-code".into(),
                raw_model: "claude-sonnet-5-5".into(),
                session_key: Some("sess-1".into()),
            })
            .unwrap();

        assert_eq!(
            res.matched_layer,
            MatchLayer::Tier {
                tier: Tier::Balanced,
                fallback_global_tool: false
            }
        );
        // Row-level priority=1 puts openrouter ahead of devops
        assert_eq!(res.candidates[0].provider_id, "openrouter");
        assert_eq!(res.candidates[1].provider_id, "devops");

        // DbRouteResolver is stateless; ContextHold is applied in router::execution::build.
        assert!(!res.sticky_locked);
        let mut open = HashSet::new();
        open.insert("openrouter".to_string());
        let resolver_cb =
            DbRouteResolver::new(db, vec!["devops".into(), "openrouter".into()], open);
        let res2 = resolver_cb
            .resolve(&RouteRequestContext {
                tool: "claude-code".into(),
                raw_model: "claude-sonnet-5-5".into(),
                session_key: Some("sess-1".into()),
            })
            .unwrap();
        assert!(!res2.sticky_locked);
        assert_eq!(res2.candidates[0].provider_id, "devops");
        assert_eq!(res2.candidates[1].provider_id, "openrouter");
    }

    #[test]
    fn resolver_detects_redundant_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("r.db")).unwrap());
        db.upsert_tier_route(
            "claude-code",
            Tier::Flagship,
            "devops",
            "claude-opus-5-5",
            None,
            None,
            RouteSource::Preset,
        )
        .unwrap();
        db.upsert_model_override(
            "claude-code",
            "claude-opus-4",
            "devops",
            "claude-opus-5-5",
            None,
            RouteSource::Manual,
        )
        .unwrap();

        let resolver = DbRouteResolver::new(db, vec![], HashSet::new());
        let red = resolver.detect_redundant_overrides("claude-code").unwrap();
        assert_eq!(red.len(), 1);
        assert_eq!(red[0].client_model, "claude-opus-4");
        assert_eq!(red[0].covered_by_tier, Tier::Flagship);
    }

    #[test]
    fn resolver_blocks_incompatible_global_wildcard_for_codex_and_agy() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("r.db")).unwrap());
        db.upsert_tier_route(
            "*",
            Tier::Balanced,
            "devops",
            "claude-sonnet-5-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();
        db.upsert_tier_route(
            "*",
            Tier::Fast,
            "devops",
            "claude-haiku-5-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();

        let resolver = DbRouteResolver::new(db, vec!["devops".into()], HashSet::new());

        // codex gpt-5 must NOT be rewritten to claude-sonnet-5-5 via tool='*'
        let codex_res = resolver
            .resolve(&RouteRequestContext {
                tool: "codex".into(),
                raw_model: "gpt-5".into(),
                session_key: None,
            })
            .unwrap();
        assert_eq!(codex_res.matched_layer, MatchLayer::Passthrough);
        assert!(codex_res.candidates.is_empty());

        // agy gemini-4-hydrogen must NOT be rewritten to claude-sonnet-5-5 via tool='*'
        let agy_res = resolver
            .resolve(&RouteRequestContext {
                tool: "agy".into(),
                raw_model: "gemini-4-hydrogen".into(),
                session_key: None,
            })
            .unwrap();
        assert_eq!(agy_res.matched_layer, MatchLayer::Passthrough);
        assert!(agy_res.candidates.is_empty());

        // claude / claude-code MUST still match tool='*'
        let claude_res = resolver
            .resolve(&RouteRequestContext {
                tool: "claude".into(),
                raw_model: "claude-sonnet-5-5".into(),
                session_key: None,
            })
            .unwrap();
        assert!(matches!(claude_res.matched_layer, MatchLayer::Tier { .. }));
        assert_eq!(claude_res.candidates[0].upstream_model, "claude-sonnet-5-5");

        // opencode requesting sonnet must still match claude-sonnet-5-5 via tool='*',
        // while a non-claude '*' target is blocked for opencode/omp/aider/cline/pi/openclaw.
        let oc_res = resolver
            .resolve(&RouteRequestContext {
                tool: "opencode".into(),
                raw_model: "sonnet".into(),
                session_key: None,
            })
            .unwrap();
        assert!(matches!(oc_res.matched_layer, MatchLayer::Tier { .. }));
        assert_eq!(oc_res.candidates[0].upstream_model, "claude-sonnet-5-5");

        let db2 = Arc::new(Database::open(&dir.path().join("r2.db")).unwrap());
        db2.upsert_tier_route(
            "*",
            Tier::Balanced,
            "devops",
            "gpt-5",
            None,
            None,
            RouteSource::Manual,
        )
        .unwrap();
        let resolver2 = DbRouteResolver::new(db2, vec!["devops".into()], HashSet::new());
        let omp_res = resolver2
            .resolve(&RouteRequestContext {
                tool: "omp".into(),
                raw_model: "sonnet".into(),
                session_key: None,
            })
            .unwrap();
        assert_eq!(omp_res.matched_layer, MatchLayer::Passthrough);
        assert!(omp_res.candidates.is_empty());
    }
}
