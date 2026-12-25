use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::models::{Provider, ToolKind};
use crate::router::classifier::ClassifyCtx;
use crate::router::decision::{resolve_effective_model, HealthSignal, RouteEntry, Router, Tier};
use crate::router::resolver::{
    DbRouteResolver, ExplainStage, ExplainStep, MatchLayer, ResolvedRoute, RouteRequestContext,
    RouteResolver,
};
use crate::router::state::RoutingState;
use crate::store::db::ProviderModelMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecMode {
    MatrixAuthoritative,
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExcludeReason {
    NotInMatrix,
    NotRegistered,
    CircuitOpen,
    GlobalRowOutsideToolRoutes,
    OutsideToolRoutes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcludedRoute {
    pub provider_id: String,
    pub reason: ExcludeReason,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteLogMeta {
    pub route_match_status: &'static str,
    pub matched_tier: Option<String>,
    pub match_layer: Option<String>,
}

pub const MAX_CONTEXT_HOLD_ENTRIES: usize = 4096;

#[derive(Debug, Clone)]
struct HoldEntry {
    provider_id: String,
    upstream_model: String,
    generation: (i64, u64),
    last_used: Instant,
}

/// Cross-request session stickiness for `MatrixAuthoritative` execution.
/// Keyed by `(tool, session_id, scope)` where `scope` is `tier:<tier>` or `ovr:<canonical>`.
#[derive(Debug, Default)]
pub struct ContextHold {
    entries: HashMap<(String, String, String), HoldEntry>,
}

impl ContextHold {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_if_valid(
        &mut self,
        key: &(String, String, String),
        cur_gen: (i64, u64),
        window: Duration,
    ) -> Option<(String, String)> {
        let valid = self
            .entries
            .get(key)
            .is_some_and(|e| e.generation == cur_gen && e.last_used.elapsed() <= window);
        if !valid {
            self.entries.remove(key);
            return None;
        }
        self.entries
            .get(key)
            .map(|e| (e.provider_id.clone(), e.upstream_model.clone()))
    }

    pub fn record(
        &mut self,
        key: (String, String, String),
        provider_id: String,
        upstream_model: String,
        generation: (i64, u64),
        window: Duration,
    ) {
        if self.entries.len() >= MAX_CONTEXT_HOLD_ENTRIES && !self.entries.contains_key(&key) {
            self.entries
                .retain(|_, v| v.last_used.elapsed() <= window && v.generation == generation);
            while self.entries.len() >= MAX_CONTEXT_HOLD_ENTRIES {
                if let Some(oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, v)| v.last_used)
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&oldest_key);
                } else {
                    break;
                }
            }
        }
        self.entries.insert(
            key,
            HoldEntry {
                provider_id,
                upstream_model,
                generation,
                last_used: Instant::now(),
            },
        );
    }

    pub fn release(&mut self, key: &(String, String, String), provider_id: &str) {
        if self
            .entries
            .get(key)
            .is_some_and(|e| e.provider_id == provider_id)
        {
            self.entries.remove(key);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExecutionPlan {
    pub mode: ExecMode,
    pub entries: Vec<RouteEntry>,
    pub resolved: Option<ResolvedRoute>,
    pub excluded: Vec<ExcludedRoute>,
    pub log_meta: RouteLogMeta,
    pub unavailable_cb_keys: Option<Vec<String>>,
    pub hold_key: Option<(String, String, String)>,
    pub generation: (i64, u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainResult {
    pub mode: ExecMode,
    pub entries: Vec<RouteEntry>,
    #[serde(default)]
    pub excluded: Vec<ExcludedRoute>,
    #[serde(default)]
    pub resolved: Option<ResolvedRoute>,
}

/// Hard-coded gateway default fallback for Agy / Gemini auxiliary models
/// when no explicit mapping or matrix cell applies.
pub fn default_gateway_model_fallback(
    client_model: Option<&str>,
    client_tool: Option<ToolKind>,
    endpoint: &str,
) -> Option<String> {
    let is_agy_or_gemini =
        client_tool == Some(ToolKind::Agy) || matches!(endpoint, "gemini" | "gemini_stream");
    if !is_agy_or_gemini {
        return None;
    }
    match client_model {
        Some("gemini-3.1-flash-lite-preview") => Some("gemini-3.8-flash".to_string()),
        _ => None,
    }
}

pub struct ExecutionInput<'a> {
    pub state: &'a Arc<RoutingState>,
    pub client_tool: Option<ToolKind>,
    pub endpoint: &'a str,
    pub raw_model: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub prompt_text: &'a str,
    pub routes: &'a [String],
    pub route_models: &'a BTreeMap<String, String>,
    pub model_override: Option<&'a str>,
    pub providers: &'a [Provider],
    pub provider_map: &'a HashMap<(ToolKind, String), &'a Provider>,
    pub router: &'a dyn Router,
    pub is_circuit_open: &'a dyn Fn(&Provider) -> bool,
    pub health_signal: &'a dyn Fn(&str) -> Option<HealthSignal>,
    pub open_circuits_for_resolver: Option<HashSet<String>>,
    pub context_hold: Option<&'a Mutex<ContextHold>>,
    pub context_hold_window: Duration,
}

fn resolve_provider<'a>(
    provider_map: &HashMap<(ToolKind, String), &'a Provider>,
    providers: &'a [Provider],
    client_tool: Option<ToolKind>,
    id: &str,
) -> Option<&'a Provider> {
    if let Some(t) = client_tool {
        if let Some(p) = provider_map.get(&(t, id.to_string())) {
            return Some(*p);
        }
    }
    providers.iter().find(|p| p.id == id)
}

fn infer_tier_for_provider(p: &Provider) -> Tier {
    let url = p.base_url.as_deref().unwrap_or("");
    if url.contains("127.0.0.1") || url.contains("localhost") || url.contains(":11434") {
        Tier::Local
    } else {
        Tier::Cloud
    }
}

/// Build the unified execution plan shared by `proxy/forward.rs` and `Core::explain_route`.
pub fn build(input: ExecutionInput<'_>) -> ExecutionPlan {
    let tool_str = input.client_tool.map(|t| t.as_str()).unwrap_or("*");
    let route_providers: Vec<&Provider> = input
        .routes
        .iter()
        .filter_map(|id| {
            resolve_provider(input.provider_map, input.providers, input.client_tool, id)
        })
        .collect();

    // Stage 2: Legacy router.plan()
    let classify_ctx = ClassifyCtx {
        endpoint: input.endpoint,
        model: input.raw_model,
        prompt: input.prompt_text,
    };
    let mut legacy_plan = input.router.plan(
        &classify_ctx,
        &route_providers,
        input.model_override,
        input.is_circuit_open,
        input.health_signal,
    );

    let raw_model_clean = input.raw_model.map(str::trim).filter(|s| !s.is_empty());

    // Switch off -> preserve exact 0.16.1 behavior
    if !input.state.routing_v2_exec {
        return build_legacy_plan(
            &input,
            &route_providers,
            &mut legacy_plan.entries,
            raw_model_clean,
            true,
        );
    }

    // Empty raw_model -> Legacy with status="none" (preserves unavailable_cb_keys when all circuits open)
    let Some(sel) = raw_model_clean else {
        return build_legacy_plan(
            &input,
            &route_providers,
            &mut legacy_plan.entries,
            None,
            false,
        );
    };

    // Stage 2b: v2 resolution
    let order: Vec<String> = if legacy_plan.entries.is_empty() {
        input.routes.to_vec()
    } else {
        legacy_plan
            .entries
            .iter()
            .map(|e| e.route_id.clone())
            .collect()
    };
    let resolver = DbRouteResolver::from_state(
        input.state.clone(),
        order,
        input.open_circuits_for_resolver.clone(),
    );
    let resolved_opt = resolver
        .resolve(&RouteRequestContext {
            tool: tool_str.to_string(),
            raw_model: sel.to_string(),
            session_key: input.session_id.map(str::to_string),
        })
        .ok();

    let Some(mut resolved) = resolved_opt else {
        return build_legacy_plan(
            &input,
            &route_providers,
            &mut legacy_plan.entries,
            Some(sel),
            false,
        );
    };

    let is_matrix_hit = matches!(
        resolved.matched_layer,
        MatchLayer::ExactOverride | MatchLayer::NormalizedOverride | MatchLayer::Tier { .. }
    ) && !resolved.candidates.is_empty();

    if !is_matrix_hit {
        let mut plan = build_legacy_plan(
            &input,
            &route_providers,
            &mut legacy_plan.entries,
            Some(sel),
            false,
        );
        plan.resolved = Some(resolved);
        return plan;
    }

    // Filter matrix candidates according to R3, wildcard expansion, registration, and circuit state.
    let tool_routes_set: HashSet<&str> = input.routes.iter().map(String::as_str).collect();
    let explicit_pids: HashSet<String> = resolved
        .candidates
        .iter()
        .filter(|c| c.provider_id != "*")
        .map(|c| c.provider_id.clone())
        .collect();

    let mut excluded: Vec<ExcludedRoute> = Vec::new();
    let mut matrix_entries: Vec<RouteEntry> = Vec::new();
    let mut matrix_cb_keys: Vec<String> = Vec::new();
    let mut all_exclusions_are_circuit = true;
    let mut had_any_candidate = false;

    for cand in &resolved.candidates {
        if cand.provider_id == "*" {
            // Wildcard provider expands across legacy_entries in order for providers not explicitly present
            for le in &legacy_plan.entries {
                if explicit_pids.contains(&le.route_id)
                    || matrix_entries.iter().any(|e| e.route_id == le.route_id)
                {
                    continue;
                }
                had_any_candidate = true;
                if let Some(p) = resolve_provider(
                    input.provider_map,
                    input.providers,
                    input.client_tool,
                    &le.route_id,
                ) {
                    let cb_key = format!("{}/{}", p.tool.as_str(), p.id);
                    matrix_cb_keys.push(cb_key);
                    if (input.is_circuit_open)(p) {
                        excluded.push(ExcludedRoute {
                            provider_id: p.id.clone(),
                            reason: ExcludeReason::CircuitOpen,
                        });
                    } else {
                        matrix_entries.push(RouteEntry {
                            route_id: p.id.clone(),
                            tool: p.tool,
                            model_override: Some(cand.upstream_model.clone()),
                            tier: infer_tier_for_provider(p),
                        });
                    }
                }
            }
            continue;
        }

        had_any_candidate = true;

        // R3: matrix rows only apply to providers present in the tool's routes.
        // tool_routes defines the allowed provider set; tier_routes / model_overrides
        // only map models and refine priority within that set.
        // When no tool_routes/global routes are configured at all (e.g. fresh setup
        // after `xfade add` + `xfade route apply` before `xfade use`), tool-specific
        // rows still resolve so `route explain` reflects the configured matrix.
        if !tool_routes_set.contains(cand.provider_id.as_str()) {
            if cand.from_global_tool {
                all_exclusions_are_circuit = false;
                excluded.push(ExcludedRoute {
                    provider_id: cand.provider_id.clone(),
                    reason: ExcludeReason::GlobalRowOutsideToolRoutes,
                });
                continue;
            }
            if !input.routes.is_empty() {
                all_exclusions_are_circuit = false;
                excluded.push(ExcludedRoute {
                    provider_id: cand.provider_id.clone(),
                    reason: ExcludeReason::OutsideToolRoutes,
                });
                continue;
            }
        }

        let Some(p) = resolve_provider(
            input.provider_map,
            input.providers,
            input.client_tool,
            &cand.provider_id,
        ) else {
            all_exclusions_are_circuit = false;
            excluded.push(ExcludedRoute {
                provider_id: cand.provider_id.clone(),
                reason: ExcludeReason::NotRegistered,
            });
            continue;
        };

        // Also ensure provider belongs to client_tool when client_tool is specified
        if let Some(ct) = input.client_tool {
            if p.tool != ct {
                all_exclusions_are_circuit = false;
                excluded.push(ExcludedRoute {
                    provider_id: cand.provider_id.clone(),
                    reason: ExcludeReason::NotRegistered,
                });
                continue;
            }
        }

        let cb_key = format!("{}/{}", p.tool.as_str(), p.id);
        matrix_cb_keys.push(cb_key);
        if (input.is_circuit_open)(p) {
            excluded.push(ExcludedRoute {
                provider_id: p.id.clone(),
                reason: ExcludeReason::CircuitOpen,
            });
            continue;
        }

        if !matrix_entries.iter().any(|e| e.route_id == p.id) {
            matrix_entries.push(RouteEntry {
                route_id: p.id.clone(),
                tool: p.tool,
                model_override: Some(cand.upstream_model.clone()),
                tier: infer_tier_for_provider(p),
            });
        }
    }

    if matrix_entries.is_empty() {
        if had_any_candidate && all_exclusions_are_circuit && !excluded.is_empty() {
            let log_meta = RouteLogMeta {
                route_match_status: "matched",
                matched_tier: resolved
                    .normalized
                    .inferred_tier
                    .map(|t| t.as_str().to_string()),
                match_layer: Some(resolved.matched_layer.label().to_string()),
            };
            return ExecutionPlan {
                mode: ExecMode::MatrixAuthoritative,
                entries: Vec::new(),
                resolved: Some(resolved),
                excluded,
                log_meta,
                unavailable_cb_keys: Some(matrix_cb_keys),
                hold_key: None,
                generation: input.state.generation,
            };
        }
        let mut plan = build_legacy_plan(
            &input,
            &route_providers,
            &mut legacy_plan.entries,
            Some(sel),
            false,
        );
        plan.excluded.extend(excluded);
        plan.resolved = Some(resolved);
        return plan;
    }

    // Any provider in routes not in matrix_entries is NotInMatrix
    let chosen_ids: HashSet<String> = matrix_entries.iter().map(|e| e.route_id.clone()).collect();
    for id in input.routes {
        if !chosen_ids.contains(id) && !excluded.iter().any(|ex| &ex.provider_id == id) {
            excluded.push(ExcludedRoute {
                provider_id: id.clone(),
                reason: ExcludeReason::NotInMatrix,
            });
        }
    }

    if input.router.is_smart() {
        resolved.trace.push(ExplainStep {
            stage: ExplainStage::HealthSort,
            detail: "smart router bypassed: matrix authoritative".to_string(),
        });
    }

    let log_meta = RouteLogMeta {
        route_match_status: "matched",
        matched_tier: resolved
            .normalized
            .inferred_tier
            .map(|t| t.as_str().to_string()),
        match_layer: Some(resolved.matched_layer.label().to_string()),
    };

    // ContextHold: move held (provider, model) to front if still in filtered matrix_entries
    let hold_scope = match &resolved.matched_layer {
        MatchLayer::Tier { tier, .. } => Some(format!("tier:{}", tier.as_str())),
        MatchLayer::ExactOverride | MatchLayer::NormalizedOverride => {
            Some(format!("ovr:{}", resolved.normalized.canonical))
        }
        MatchLayer::Passthrough => None,
    };
    let hold_key = input
        .session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .zip(hold_scope)
        .map(|(sess, scope)| (tool_str.to_string(), sess.to_string(), scope));

    if let (Some(ref hk), Some(hold_mtx)) = (&hold_key, input.context_hold) {
        if let Some((held_pid, held_model)) = hold_mtx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_if_valid(hk, input.state.generation, input.context_hold_window)
        {
            if let Some(pos) = matrix_entries.iter().position(|e| {
                e.route_id == held_pid && e.model_override.as_deref() == Some(held_model.as_str())
            }) {
                if pos > 0 {
                    let held = matrix_entries.remove(pos);
                    matrix_entries.insert(0, held);
                }
                resolved.sticky_locked = true;
                resolved.trace.push(ExplainStep {
                    stage: ExplainStage::ContextHold,
                    detail: format!("locked to {held_pid}/{held_model}"),
                });
            }
        }
    }

    ExecutionPlan {
        mode: ExecMode::MatrixAuthoritative,
        entries: matrix_entries,
        resolved: Some(resolved),
        excluded,
        log_meta,
        unavailable_cb_keys: None,
        hold_key,
        generation: input.state.generation,
    }
}

fn build_legacy_plan(
    input: &ExecutionInput<'_>,
    route_providers: &[&Provider],
    legacy_entries: &mut Vec<RouteEntry>,
    raw_model: Option<&str>,
    allow_v2_model_override_in_legacy: bool,
) -> ExecutionPlan {
    if legacy_entries.is_empty() {
        let cb_keys: Vec<String> = route_providers
            .iter()
            .map(|p| format!("{}/{}", p.tool.as_str(), p.id))
            .collect();
        return ExecutionPlan {
            mode: ExecMode::Legacy,
            entries: Vec::new(),
            resolved: None,
            excluded: Vec::new(),
            log_meta: RouteLogMeta {
                route_match_status: if raw_model.is_some() {
                    "unmatched"
                } else {
                    "none"
                },
                matched_tier: None,
                match_layer: None,
            },
            unavailable_cb_keys: Some(cb_keys),
            hold_key: None,
            generation: input.state.generation,
        };
    }

    let tool_str = input.client_tool.map(|t| t.as_str()).unwrap_or("*");
    let mut v2_resolved: Option<ResolvedRoute> = None;
    if allow_v2_model_override_in_legacy {
        if let Some(sel) = raw_model {
            let order: Vec<String> = legacy_entries.iter().map(|e| e.route_id.clone()).collect();
            let resolver = DbRouteResolver::from_state(
                input.state.clone(),
                order,
                input.open_circuits_for_resolver.clone(),
            );
            v2_resolved = resolver
                .resolve(&RouteRequestContext {
                    tool: tool_str.to_string(),
                    raw_model: sel.to_string(),
                    session_key: input.session_id.map(str::to_string),
                })
                .ok()
                .filter(|r| {
                    !matches!(r.matched_layer, MatchLayer::Passthrough) && !r.candidates.is_empty()
                });
        }
    }

    let legacy_mappings = if v2_resolved.is_some() {
        None
    } else {
        raw_model.and_then(|sel| {
            crate::model_alias::resolve_client_mappings_from_map(
                &input.state.legacy_model_mappings,
                sel,
            )
        })
    };

    let log_meta = if raw_model.is_none() {
        RouteLogMeta {
            route_match_status: "none",
            matched_tier: None,
            match_layer: None,
        }
    } else if let Some(ref resolved) = v2_resolved {
        RouteLogMeta {
            route_match_status: "matched",
            matched_tier: resolved
                .normalized
                .inferred_tier
                .map(|t| t.as_str().to_string()),
            match_layer: Some(resolved.matched_layer.label().to_string()),
        }
    } else if legacy_mappings.is_some() {
        RouteLogMeta {
            route_match_status: "legacy",
            matched_tier: None,
            match_layer: None,
        }
    } else {
        RouteLogMeta {
            route_match_status: "unmatched",
            matched_tier: None,
            match_layer: None,
        }
    };

    let client_mappings: Option<ProviderModelMap> = if let Some(ref resolved) = v2_resolved {
        let mut map = ProviderModelMap::new();
        for c in &resolved.candidates {
            map.insert(c.provider_id.clone(), c.upstream_model.clone());
        }
        Some(map)
    } else {
        legacy_mappings
    };

    for entry in legacy_entries.iter_mut() {
        entry.model_override = resolve_effective_model(
            &entry.route_id,
            raw_model,
            client_mappings.as_ref(),
            input.route_models,
            input.model_override,
        )
        .or_else(|| default_gateway_model_fallback(raw_model, input.client_tool, input.endpoint));
    }

    if client_mappings.is_none() && input.state.models_merge {
        if let Some(sel) = raw_model {
            if let Some(mr) = input.state.model_route_for(sel) {
                if let Some(pos) = legacy_entries
                    .iter()
                    .position(|e| e.route_id == mr.route_id)
                {
                    let mut pinned = legacy_entries.remove(pos);
                    pinned.model_override = Some(mr.upstream_model.clone());
                    legacy_entries.insert(0, pinned);
                }
            }
        }
    }

    ExecutionPlan {
        mode: ExecMode::Legacy,
        entries: legacy_entries.clone(),
        resolved: v2_resolved,
        excluded: Vec::new(),
        log_meta,
        unavailable_cb_keys: None,
        hold_key: None,
        generation: input.state.generation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_hold_evicts_expired_and_caps_at_4096() {
        let mut hold = ContextHold::default();
        let window = Duration::from_secs(60);
        for i in 0..5000usize {
            let key = (
                "claude".to_string(),
                format!("sess-{i}"),
                "tier:balanced".to_string(),
            );
            hold.record(
                key,
                "devops".to_string(),
                "claude-sonnet-5".to_string(),
                (1, 1),
                window,
            );
        }
        assert!(hold.len() <= MAX_CONTEXT_HOLD_ENTRIES);
    }

    #[test]
    fn context_hold_invalidates_on_generation_change_and_release() {
        let mut hold = ContextHold::default();
        let window = Duration::from_secs(60);
        let k_opus = (
            "claude".to_string(),
            "s1".to_string(),
            "tier:flagship".to_string(),
        );
        let k_haiku = (
            "claude".to_string(),
            "s1".to_string(),
            "tier:fast".to_string(),
        );
        hold.record(
            k_opus.clone(),
            "devops".to_string(),
            "claude-opus-5".to_string(),
            (1, 1),
            window,
        );
        hold.record(
            k_haiku.clone(),
            "office".to_string(),
            "claude-haiku-5".to_string(),
            (1, 1),
            window,
        );
        assert_eq!(
            hold.get_if_valid(&k_opus, (1, 1), window).as_ref(),
            Some(&("devops".to_string(), "claude-opus-5".to_string()))
        );
        // H3: separate scope holds independently
        assert_eq!(
            hold.get_if_valid(&k_haiku, (1, 1), window).as_ref(),
            Some(&("office".to_string(), "claude-haiku-5".to_string()))
        );
        // H2: release only drops matching provider
        hold.release(&k_opus, "devops");
        assert!(hold.get_if_valid(&k_opus, (1, 1), window).is_none());
        // H4: generation mismatch invalidates hold
        assert!(hold.get_if_valid(&k_haiku, (1, 2), window).is_none());
    }
}
