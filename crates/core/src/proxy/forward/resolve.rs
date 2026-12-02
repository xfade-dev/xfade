use super::*;

/// Resolved route config + provider map (result of `resolve_routes`).
pub(super) struct ResolvedRoutes<'a> {
    pub(super) routes: Vec<String>,
    pub(super) model_override: Option<String>,
    pub(super) target_protocol: String,
    pub(super) provider_map:
        std::collections::HashMap<(ToolKind, String), &'a crate::models::Provider>,
    /// Per-provider model overrides (`--route-model id=model`); empty when
    /// only the global `--model` fallback is configured.
    pub(super) route_models: std::collections::BTreeMap<String, String>,
    /// Whether qualifying 4xx responses should trigger failover.
    pub(super) failover_4xx: bool,
}

/// Resolve a route ID to its `Provider`, preferring `(client_tool, id)` so
/// two tools sharing the same provider ID (e.g. `claude/devops` and
/// `pi/devops`) never cross-read each other's keys or config. Falls back to
/// any provider with matching `id` when `client_tool` is `None` or the route
/// intentionally references another tool's provider.
pub(super) fn resolve_provider<'a>(
    provider_map: &std::collections::HashMap<(ToolKind, String), &'a crate::models::Provider>,
    providers: &'a [crate::models::Provider],
    client_tool: Option<ToolKind>,
    id: &str,
) -> Option<&'a crate::models::Provider> {
    if let Some(tool) = client_tool {
        if let Some(p) = provider_map.get(&(tool, id.to_string())) {
            return Some(*p);
        }
    }
    providers.iter().find(|p| p.id == id)
}

/// Resolve routes and the provider map from the cached [`RoutingState`].
/// Returns a 503 response if no routes.
pub(super) fn resolve_routes<'a>(
    state: &'a crate::router::state::RoutingState,
    client_tool: Option<ToolKind>,
) -> Result<ResolvedRoutes<'a>, Box<Response>> {
    let (routes, model_override, target_protocol) = match state
        .effective_routes_for_tool(client_tool)
    {
        Some(cfg) => cfg.clone(),
        None => {
            return Err(Box::new(
                Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(
                        r#"{"error":{"code":"no_routes_configured","message":"no routes configured; use `xfade proxy use <name>`"}}"#
                            .into(),
                    )
                    .unwrap(),
            ));
        }
    };
    let provider_map: std::collections::HashMap<(ToolKind, String), &crate::models::Provider> =
        state
            .providers
            .iter()
            .map(|p| ((p.tool, p.id.clone()), p))
            .collect();
    Ok(ResolvedRoutes {
        routes,
        model_override,
        target_protocol,
        provider_map,
        route_models: state.route_models.clone(),
        failover_4xx: state.failover_4xx,
    })
}
