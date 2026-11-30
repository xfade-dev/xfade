//! Route planning and tiered routing decisions (Smart Fader).

use serde::{Deserialize, Serialize};

use crate::models::{Provider, ToolKind};
use crate::router::classifier::{ClassifyCtx, Intent, IntentClassifier, KeywordClassifier};

/// Provider tier: local model (cheap/fast) vs cloud (stronger), plus the
/// fallback bucket label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Local,
    Cloud,
    Fallback,
}

/// Recent health of one provider, used to order routes within a tier
/// bucket: lower error rate first, then lower latency. `None` (no data)
/// keeps the configured position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HealthSignal {
    /// Errors / requests over the stats window, 0.0..=1.0.
    pub error_rate: f64,
    /// Average request latency in ms over the stats window.
    pub avg_ms: i64,
}

/// One executable route: which provider, with which model override, in which
/// bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteEntry {
    pub route_id: String,
    pub tool: ToolKind,
    pub model_override: Option<String>,
    pub tier: Tier,
}

/// The router's decision for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlan {
    /// Entries in execution order (primary bucket first, then fallback).
    pub entries: Vec<RouteEntry>,
    pub intent: Intent,
    /// Human-readable explanation (observability: logs / future TUI).
    pub reason: String,
}

/// Pluggable route planner.
///
/// `routes` is the configured route set in configured order (as from
/// `xfade proxy use`); `open` reports whether a provider's circuit breaker
/// is currently open (open routes are skipped).
pub trait Router: Send + Sync {
    /// Whether this router classifies requests. When false, callers skip
    /// prompt extraction entirely — the static path stays zero-overhead.
    fn is_smart(&self) -> bool {
        false
    }

    fn plan(
        &self,
        ctx: &ClassifyCtx<'_>,
        routes: &[&Provider],
        model_override: Option<&str>,
        open: &dyn Fn(&Provider) -> bool,
        health: &dyn Fn(&str) -> Option<HealthSignal>,
    ) -> RoutePlan;
}

/// Static router (Smart Fader off): preserve the configured order exactly.
pub struct DefaultRouter;

impl Router for DefaultRouter {
    fn plan(
        &self,
        _ctx: &ClassifyCtx<'_>,
        routes: &[&Provider],
        model_override: Option<&str>,
        open: &dyn Fn(&Provider) -> bool,
        _health: &dyn Fn(&str) -> Option<HealthSignal>,
    ) -> RoutePlan {
        let entries = routes
            .iter()
            .filter(|p| !open(p))
            .map(|p| RouteEntry {
                route_id: p.id.clone(),
                tool: p.tool,
                model_override: model_override.map(String::from),
                tier: provider_tier(p),
            })
            .collect();
        RoutePlan {
            entries,
            intent: Intent::Unknown,
            reason: "static route order".into(),
        }
    }
}

/// Resolve the effective model override for one route:
/// 1. If a client model alias is requested and has an explicit mapping for this route, use it.
/// 2. If the alias has a wildcard ("*") mapping, use that fallback.
/// 3. Otherwise a per-provider entry (`--route-model id=model`) wins.
/// 4. Otherwise the global `--model` fallback applies.
/// 5. A route with none of the above falls back to `None` (passthrough of client's model).
pub fn resolve_effective_model(
    route_id: &str,
    client_model: Option<&str>,
    client_mappings: Option<&std::collections::BTreeMap<String, String>>,
    route_models: &std::collections::BTreeMap<String, String>,
    global: Option<&str>,
) -> Option<String> {
    if let (Some(_), Some(mappings)) = (client_model, client_mappings) {
        if let Some(target) = mappings.get(route_id) {
            return Some(target.clone());
        }
        if let Some(wildcard) = mappings.get("*") {
            return Some(wildcard.clone());
        }
    }
    route_models
        .get(route_id)
        .cloned()
        .or_else(|| global.map(String::from))
}

/// Convenience wrapper for legacy/simple resolution without client alias mappings.
pub fn resolve_model_for(
    route_id: &str,
    route_models: &std::collections::BTreeMap<String, String>,
    global: Option<&str>,
) -> Option<String> {
    resolve_effective_model(route_id, None, None, route_models, global)
}

/// Determine a provider's tier: explicit `extra.tier` wins; otherwise a
/// loopback base_url is local, everything else cloud.
pub fn provider_tier(p: &Provider) -> Tier {
    if let Some(t) = p.extra.get("tier").and_then(|v| v.as_str()) {
        return match t {
            "local" => Tier::Local,
            _ => Tier::Cloud,
        };
    }
    match p.base_url.as_deref() {
        Some(u) if is_loopback_url(u) => Tier::Local,
        _ => Tier::Cloud,
    }
}

/// Loopback heuristic: bare-host local runtimes (Ollama, LM Studio, MLX
/// servers). The marker must be the URL *host* — a `127.0.0.1.evil.com`
/// host or a `127.0.0.1` path segment is not loopback.
fn is_loopback_url(u: &str) -> bool {
    // Strip an optional scheme, then keep only the authority component.
    let after_scheme = u.split_once("://").map(|(_, rest)| rest).unwrap_or(u);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    // Drop any userinfo, then split host from port (bracketed IPv6 first).
    let hostport = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(rest) = hostport.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Light intents run local-first; heavy intents run cloud-first; unknown
/// keeps the configured order.
fn light(intent: Intent) -> bool {
    matches!(
        intent,
        Intent::ExplainError | Intent::WriteTest | Intent::StaticCheck | Intent::SmallRefactor
    )
}

/// Pure tier-bucket planning for a known intent.
pub fn plan_for_intent(
    intent: Intent,
    routes: &[&Provider],
    model_override: Option<&str>,
    open: &dyn Fn(&Provider) -> bool,
    health: &dyn Fn(&str) -> Option<HealthSignal>,
) -> RoutePlan {
    let usable: Vec<&Provider> = routes.iter().copied().filter(|p| !open(p)).collect();
    let entry_for = |p: &Provider| RouteEntry {
        route_id: p.id.clone(),
        tool: p.tool,
        model_override: model_override.map(String::from),
        tier: provider_tier(p),
    };
    // Within a bucket: healthiest first (error rate, then latency). A
    // missing signal keeps the configured position relative to signalled
    // providers — stable sort, no data = no demotion beyond that.
    let sort_bucket = |bucket: &mut Vec<RouteEntry>| {
        bucket.sort_by(|a, b| {
            let ha = health(&a.route_id);
            let hb = health(&b.route_id);
            match (ha, hb) {
                (Some(x), Some(y)) => x
                    .error_rate
                    .total_cmp(&y.error_rate)
                    .then(x.avg_ms.cmp(&y.avg_ms)),
                // No signal sorts after any signalled provider, equal among
                // themselves (stable → configured order preserved).
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        });
    };

    let (entries, reason) = if intent == Intent::Unknown {
        // Unknown intent: keep the configured order exactly (only
        // circuit-open routes are dropped).
        (
            usable.iter().map(|p| entry_for(p)).collect(),
            "unknown intent: static route order".to_string(),
        )
    } else {
        let mut local = Vec::new();
        let mut cloud = Vec::new();
        for p in &usable {
            let e = entry_for(p);
            if e.tier == Tier::Local {
                local.push(e);
            } else {
                cloud.push(e);
            }
        }
        sort_bucket(&mut local);
        sort_bucket(&mut cloud);
        if light(intent) {
            let mut entries = local.clone();
            entries.extend(cloud.clone());
            (
                entries,
                format!(
                    "{intent:?}: local-first with cloud fallback ({} local, {} cloud)",
                    local.len(),
                    cloud.len()
                ),
            )
        } else {
            let mut entries = cloud.clone();
            entries.extend(local.clone());
            (
                entries,
                format!(
                    "{intent:?}: cloud-first with local fallback ({} cloud, {} local)",
                    cloud.len(),
                    local.len()
                ),
            )
        }
    };

    RoutePlan {
        entries,
        intent,
        reason,
    }
}

/// Classify the request (keyword rules) and plan the tier buckets for it.
pub fn plan_routes(
    ctx: &ClassifyCtx<'_>,
    routes: &[&Provider],
    model_override: Option<&str>,
    open: &dyn Fn(&Provider) -> bool,
    health: &dyn Fn(&str) -> Option<HealthSignal>,
) -> RoutePlan {
    let intent = KeywordClassifier.classify(ctx);
    plan_for_intent(intent, routes, model_override, open, health)
}

/// Convenience: the phase-one smart router (keyword classifier + tier rules).
pub struct SmartRouter {
    pub classifier: Box<dyn IntentClassifier>,
}

impl Default for SmartRouter {
    fn default() -> Self {
        Self {
            classifier: Box::new(KeywordClassifier),
        }
    }
}

impl Router for SmartRouter {
    fn is_smart(&self) -> bool {
        true
    }

    fn plan(
        &self,
        ctx: &ClassifyCtx<'_>,
        routes: &[&Provider],
        model_override: Option<&str>,
        open: &dyn Fn(&Provider) -> bool,
        health: &dyn Fn(&str) -> Option<HealthSignal>,
    ) -> RoutePlan {
        let intent = self.classifier.classify(ctx);
        plan_for_intent(intent, routes, model_override, open, health)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(id: &str, base_url: Option<&str>, extra: serde_json::Value) -> Provider {
        let mut p = Provider::new(
            id,
            crate::models::ToolKind::OpenCode,
            base_url.map(String::from),
        );
        p.extra = extra;
        p
    }

    fn cloud(id: &str) -> Provider {
        provider(id, Some("https://api.example.com/v1"), json!({}))
    }

    fn local(id: &str) -> Provider {
        provider(id, Some("http://127.0.0.1:8080/v1"), json!({}))
    }

    fn ctx(prompt: &str) -> ClassifyCtx<'_> {
        ClassifyCtx {
            endpoint: "chat",
            model: None,
            prompt,
        }
    }

    fn ids(plan: &RoutePlan) -> Vec<String> {
        plan.entries.iter().map(|e| e.route_id.clone()).collect()
    }

    fn none_open(_: &Provider) -> bool {
        false
    }

    fn refs(routes: &[Provider]) -> Vec<&Provider> {
        routes.iter().collect()
    }

    fn no_health(_: &str) -> Option<HealthSignal> {
        None
    }

    const LIGHT: &str = "why does this fail to compile?";
    const HEAVY: &str = "restructure the whole proxy module into layers";

    #[test]
    fn resolve_model_for_prefers_per_route_entry() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("freebuff".to_string(), "z-ai/glm-5.3-flash".to_string());
        assert_eq!(
            resolve_model_for("freebuff", &map, Some("global-fallback")),
            Some("z-ai/glm-5.3-flash".to_string())
        );
    }

    #[test]
    fn resolve_model_for_falls_back_to_global() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("freebuff".to_string(), "z-ai/glm-5.3-flash".to_string());
        assert_eq!(
            resolve_model_for("omni", &map, Some("global-fallback")),
            Some("global-fallback".to_string())
        );
    }

    #[test]
    fn resolve_model_for_none_when_no_entry_no_global() {
        let map = std::collections::BTreeMap::new();
        assert_eq!(resolve_model_for("omni", &map, None), None);
    }

    #[test]
    fn resolve_model_for_empty_map_equals_global_only() {
        let map = std::collections::BTreeMap::new();
        // An empty map is the pre-feature configuration: the global value
        // (or passthrough) is the only source.
        assert_eq!(
            resolve_model_for("yy", &map, Some("m-x")),
            Some("m-x".to_string())
        );
        assert_eq!(resolve_model_for("yy", &map, None), None);
    }

    #[test]
    fn test_resolve_effective_model_precedence_hierarchy() {
        let mut mappings = std::collections::BTreeMap::new();
        mappings.insert("anthropic".to_string(), "claude-3-7-sonnet".to_string());
        mappings.insert("*".to_string(), "wildcard-sonnet".to_string());

        let mut route_models = std::collections::BTreeMap::new();
        route_models.insert("anthropic".to_string(), "fixed-route-claude".to_string());
        route_models.insert("deepseek".to_string(), "fixed-route-deepseek".to_string());

        let global = Some("global-fallback");

        // 1. Exact alias mapping beats route_model and global
        let res1 = resolve_effective_model(
            "anthropic",
            Some("sonnet"),
            Some(&mappings),
            &route_models,
            global,
        );
        assert_eq!(res1.as_deref(), Some("claude-3-7-sonnet"));

        // 2. Wildcard mapping beats route_model and global when provider is unmapped
        let res2 = resolve_effective_model(
            "deepseek",
            Some("sonnet"),
            Some(&mappings),
            &route_models,
            global,
        );
        assert_eq!(res2.as_deref(), Some("wildcard-sonnet"));

        // 3. When alias mapping has no exact and no wildcard, route_model wins
        let mut mappings_no_wildcard = std::collections::BTreeMap::new();
        mappings_no_wildcard.insert("anthropic".to_string(), "claude-3-7-sonnet".to_string());
        let res3 = resolve_effective_model(
            "deepseek",
            Some("sonnet"),
            Some(&mappings_no_wildcard),
            &route_models,
            global,
        );
        assert_eq!(res3.as_deref(), Some("fixed-route-deepseek"));

        // 4. When no route_model, global wins
        let res4 = resolve_effective_model(
            "openrouter",
            Some("sonnet"),
            Some(&mappings_no_wildcard),
            &route_models,
            global,
        );
        assert_eq!(res4.as_deref(), Some("global-fallback"));

        // 5. When no global and no mapping, passthrough (None)
        let res5 = resolve_effective_model(
            "openrouter",
            Some("sonnet"),
            Some(&mappings_no_wildcard),
            &route_models,
            None,
        );
        assert_eq!(res5, None);
    }

    #[test]
    fn routers_advertise_smartness() {
        // forward.rs skips prompt extraction entirely when the active
        // router is not smart, so the flag must be correct on both.
        assert!(!DefaultRouter.is_smart());
        assert!(SmartRouter::default().is_smart());
    }

    #[test]
    fn health_orders_bucket_healthy_first() {
        // Same (local) tier: l-sick has a high error rate, l-healthy is
        // clean. Configured order is sick first; health must flip it.
        let routes = vec![local("l-sick"), local("l-healthy"), cloud("c")];
        let health = |id: &str| -> Option<HealthSignal> {
            match id {
                "l-sick" => Some(HealthSignal {
                    error_rate: 0.5,
                    avg_ms: 800,
                }),
                "l-healthy" => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 100,
                }),
                _ => None,
            }
        };
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &health);
        assert_eq!(ids(&plan), vec!["l-healthy", "l-sick", "c"]);
    }

    #[test]
    fn health_ties_break_on_latency() {
        let routes = vec![local("l-slow"), local("l-fast")];
        let health = |id: &str| -> Option<HealthSignal> {
            match id {
                "l-slow" => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 900,
                }),
                "l-fast" => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 120,
                }),
                _ => None,
            }
        };
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &health);
        assert_eq!(ids(&plan), vec!["l-fast", "l-slow"]);
    }

    #[test]
    fn health_no_signal_keeps_configured_order() {
        // No stats for anyone: bucketing still applies, within-bucket order
        // stays as configured.
        let routes = vec![local("l2"), local("l1"), cloud("c")];
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["l2", "l1", "c"]);
    }

    #[test]
    fn health_sorts_each_bucket_independently() {
        // Both buckets get health-ordered; light intent keeps local-first.
        let routes = vec![
            local("l-sick"),
            local("l-ok"),
            cloud("c-sick"),
            cloud("c-ok"),
        ];
        let health = |id: &str| -> Option<HealthSignal> {
            match id {
                "l-sick" | "c-sick" => Some(HealthSignal {
                    error_rate: 0.9,
                    avg_ms: 500,
                }),
                _ => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 50,
                }),
            }
        };
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &health);
        assert_eq!(ids(&plan), vec!["l-ok", "l-sick", "c-ok", "c-sick"]);
    }

    #[test]
    fn unknown_intent_ignores_health_ordering() {
        // Unknown intent = static order contract; health is not consulted
        // for reordering (only circuit-open routes are dropped).
        let routes = vec![local("l-sick"), local("l-healthy")];
        let health = |id: &str| -> Option<HealthSignal> {
            match id {
                "l-sick" => Some(HealthSignal {
                    error_rate: 0.9,
                    avg_ms: 500,
                }),
                _ => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 50,
                }),
            }
        };
        let plan = plan_routes(&ctx("hello"), &refs(&routes), None, &none_open, &health);
        assert_eq!(ids(&plan), vec!["l-sick", "l-healthy"]);
    }

    #[test]
    fn health_missing_signal_sorts_after_signalled() {
        // A provider with no stats (freshly added) sorts after providers
        // with known health, but before nothing else changes: it is not
        // mistaken for "perfectly healthy" (which would starve proven
        // routes) nor for "unhealthy" (which would bury it below the
        // fallback bucket).
        let routes = vec![local("l-new"), local("l-known-bad"), local("l-known-ok")];
        let health = |id: &str| -> Option<HealthSignal> {
            match id {
                "l-known-bad" => Some(HealthSignal {
                    error_rate: 0.4,
                    avg_ms: 300,
                }),
                "l-known-ok" => Some(HealthSignal {
                    error_rate: 0.0,
                    avg_ms: 90,
                }),
                _ => None,
            }
        };
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &health);
        assert_eq!(ids(&plan), vec!["l-known-ok", "l-known-bad", "l-new"]);
    }

    #[test]
    fn tier_reads_extra_before_heuristic() {
        let explicit = provider(
            "mlx",
            Some("https://api.example.com/v1"),
            json!({"tier": "local"}),
        );
        assert_eq!(provider_tier(&explicit), Tier::Local);

        let loopback = provider("ollama", Some("http://127.0.0.1:11434/v1"), json!({}));
        assert_eq!(provider_tier(&loopback), Tier::Local);

        let localhost = provider("lm", Some("http://localhost:1234/v1"), json!({}));
        assert_eq!(provider_tier(&localhost), Tier::Local);

        let remote = provider("or", Some("https://openrouter.ai/api/v1"), json!({}));
        assert_eq!(provider_tier(&remote), Tier::Cloud);

        let official = provider("official", None, json!({}));
        assert_eq!(provider_tier(&official), Tier::Cloud);
    }

    #[test]
    fn tier_loopback_markers_must_be_the_host() {
        // A lookalike host is not loopback: the marker must equal the URL
        // host, not merely appear somewhere in the string.
        let subdomain = provider("evil", Some("http://127.0.0.1.evil.com/v1"), json!({}));
        assert_eq!(provider_tier(&subdomain), Tier::Cloud);

        let suffix = provider("evil2", Some("https://localhost.evil.com/v1"), json!({}));
        assert_eq!(provider_tier(&suffix), Tier::Cloud);

        // Markers in the path/query don't count either.
        let in_path = provider("p", Some("https://api.example.com/127.0.0.1/v1"), json!({}));
        assert_eq!(provider_tier(&in_path), Tier::Cloud);

        // Genuine loopback forms still classify local.
        let ipv6 = provider("v6", Some("http://[::1]:8080/v1"), json!({}));
        assert_eq!(provider_tier(&ipv6), Tier::Local);

        let bare = provider("bare", Some("127.0.0.1:11434"), json!({}));
        assert_eq!(provider_tier(&bare), Tier::Local);

        let userinfo = provider("u", Some("http://user@localhost:1234/v1"), json!({}));
        assert_eq!(provider_tier(&userinfo), Tier::Local);
    }

    #[test]
    fn default_router_preserves_configured_order() {
        let routes = vec![cloud("a"), local("b"), cloud("c")];
        let plan = DefaultRouter.plan(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["a", "b", "c"]);
    }

    #[test]
    fn default_router_carries_model_override_and_skips_open_circuits() {
        let routes = vec![cloud("a"), cloud("b")];
        let open = |p: &Provider| p.id == "a";
        let plan = DefaultRouter.plan(&ctx("hi"), &refs(&routes), Some("m-x"), &open, &no_health);
        assert_eq!(ids(&plan), vec!["b"]);
        assert_eq!(plan.entries[0].model_override.as_deref(), Some("m-x"));
    }

    #[test]
    fn light_intent_prefers_local_then_cloud() {
        let routes = vec![cloud("a"), local("b"), cloud("c"), local("d")];
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["b", "d", "a", "c"]);
        assert_eq!(plan.intent, Intent::ExplainError);
    }

    #[test]
    fn heavy_intent_prefers_cloud_then_local() {
        let routes = vec![local("b"), cloud("a"), local("d"), cloud("c")];
        let plan = plan_routes(&ctx(HEAVY), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["a", "c", "b", "d"]);
        assert_eq!(plan.intent, Intent::BigRefactor);
    }

    #[test]
    fn unknown_intent_keeps_static_order() {
        let routes = vec![cloud("a"), local("b")];
        let plan = plan_routes(
            &ctx("hello there"),
            &refs(&routes),
            None,
            &none_open,
            &no_health,
        );
        assert_eq!(ids(&plan), vec!["a", "b"]);
        assert_eq!(plan.intent, Intent::Unknown);
    }

    #[test]
    fn single_bucket_keeps_configured_order() {
        // All-cloud routes with a light intent: no reordering opportunity.
        let routes = vec![cloud("c2"), cloud("c1")];
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["c2", "c1"]);
    }

    #[test]
    fn open_circuits_are_skipped_before_bucketing() {
        let routes = vec![local("l1"), local("l2"), cloud("c1")];
        let open = |p: &Provider| p.id == "l1";
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &open, &no_health);
        assert_eq!(ids(&plan), vec!["l2", "c1"]);
    }

    #[test]
    fn plan_records_reason() {
        let routes = vec![local("l1")];
        let plan = plan_routes(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert!(!plan.reason.is_empty());
    }

    #[test]
    fn smart_router_classifies_and_buckets() {
        let routes = vec![cloud("a"), local("b")];
        let router = SmartRouter::default();
        let plan = router.plan(&ctx(LIGHT), &refs(&routes), None, &none_open, &no_health);
        assert_eq!(ids(&plan), vec!["b", "a"]);
        assert_eq!(plan.intent, Intent::ExplainError);
    }
}
