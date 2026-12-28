//! Routing matrix, route plans and execution diffs (`impl Core`).

use super::*;

struct ExplainDraft<'a> {
    routes: &'a [String],
    route_models: &'a std::collections::BTreeMap<String, String>,
    model_override: Option<&'a str>,
}

impl Core {
    pub(super) fn canonical_tool_str(tool: &str) -> &str {
        ToolKind::canonical_str(tool)
    }

    pub(super) fn tool_provider_order(&self, tool: &str) -> Result<Vec<String>> {
        let canon = Self::canonical_tool_str(tool);
        let mut order = Vec::new();
        if let Ok(Some(tr)) = self.db.get_tool_routes(canon) {
            order.extend(tr.0);
        } else if let Ok(Some(pr)) = self.db.get_routes() {
            order.extend(pr.0);
        }
        for p in self.list(None)? {
            if (canon == "*" || p.tool.as_str() == canon) && !order.contains(&p.id) {
                order.push(p.id);
            }
        }
        Ok(order)
    }

    pub(super) fn providers_for_tool(&self, tool: &str) -> Result<Vec<Provider>> {
        let canon = Self::canonical_tool_str(tool);
        let parsed = ToolKind::ALL.into_iter().find(|k| k.as_str() == canon);
        self.list(parsed)
    }

    pub fn get_routing_matrix(
        &self,
        tool: &str,
        runtime: Option<&RuntimeSnapshot>,
    ) -> Result<crate::router::plan::RoutingMatrixView> {
        let canon = Self::canonical_tool_str(tool);
        let order = self.tool_provider_order(canon)?;
        let open_circuits = runtime.map(|rt| rt.open_circuits_for_tool(canon));
        crate::router::plan::build_routing_matrix_view(
            &self.db_arc(),
            canon,
            order,
            open_circuits.as_ref(),
        )
    }

    pub fn explain_route(
        &self,
        tool: &str,
        raw_model: &str,
        runtime: Option<&RuntimeSnapshot>,
    ) -> Result<crate::router::execution::ExplainResult> {
        self.explain_route_inner(tool, raw_model, runtime, None, None)
    }

    /// Evaluate route resolution under a specific saved profile overlay without
    /// modifying active global tables.
    pub fn explain_route_with_profile(
        &self,
        tool: &str,
        raw_model: &str,
        runtime: Option<&RuntimeSnapshot>,
        profile: &str,
    ) -> Result<crate::router::execution::ExplainResult> {
        self.explain_route_inner(tool, raw_model, runtime, None, Some(profile))
    }

    /// Evaluate route resolution against an unsaved draft route list and
    /// per-route model map (used by the TUI Proxy Routes inline Explain bar).
    pub fn explain_route_with_draft(
        &self,
        tool: &str,
        raw_model: &str,
        runtime: Option<&RuntimeSnapshot>,
        draft_routes: &[String],
        draft_route_models: &std::collections::BTreeMap<String, String>,
        draft_model_override: Option<&str>,
    ) -> Result<crate::router::execution::ExplainResult> {
        self.explain_route_inner(
            tool,
            raw_model,
            runtime,
            Some(ExplainDraft {
                routes: draft_routes,
                route_models: draft_route_models,
                model_override: draft_model_override,
            }),
            None,
        )
    }

    fn explain_route_inner(
        &self,
        tool: &str,
        raw_model: &str,
        runtime: Option<&RuntimeSnapshot>,
        draft: Option<ExplainDraft<'_>>,
        profile: Option<&str>,
    ) -> Result<crate::router::execution::ExplainResult> {
        let canon = Self::canonical_tool_str(tool);
        let parsed_tool = ToolKind::ALL.into_iter().find(|k| k.as_str() == canon);
        let base_state = crate::router::state::RoutingState::load(&self.db)?;
        let state = match profile {
            Some(name) => {
                let overlaid = base_state.with_profile_override(name).ok_or_else(|| {
                    CoreError::ConfigParse {
                        path: "model_map_profile".into(),
                        msg: format!("profile '{name}' not found"),
                    }
                })?;
                std::sync::Arc::new(overlaid)
            }
            None => std::sync::Arc::new(base_state),
        };
        let (saved_routes, saved_override, _target_protocol) = state
            .effective_routes_for_tool(parsed_tool)
            .cloned()
            .unwrap_or_default();
        let (routes, route_models, model_override) = match draft {
            Some(d) => (d.routes, d.route_models, d.model_override),
            None => (
                saved_routes.as_slice(),
                &state.route_models,
                saved_override.as_deref(),
            ),
        };
        let mut provider_map: std::collections::HashMap<(ToolKind, String), &Provider> =
            std::collections::HashMap::new();
        for p in &state.providers {
            provider_map.insert((p.tool, p.id.clone()), p);
        }
        let open_circuits = runtime.map(|rt| rt.open_circuits_for_tool(canon));
        let router: Box<dyn crate::router::decision::Router> = if state.smart_enabled {
            Box::new(crate::router::decision::SmartRouter::default())
        } else {
            Box::new(crate::router::decision::DefaultRouter)
        };
        let is_circuit_open_fn = |p: &Provider| {
            open_circuits
                .as_ref()
                .is_some_and(|set| set.contains(&p.id))
        };
        let health_fn = |_: &str| None;

        let exec_plan = crate::router::execution::build(crate::router::execution::ExecutionInput {
            state: &state,
            client_tool: parsed_tool,
            endpoint: "messages",
            raw_model: Some(raw_model),
            session_id: None,
            prompt_text: "",
            routes,
            route_models,
            model_override,
            providers: &state.providers,
            provider_map: &provider_map,
            router: &*router,
            is_circuit_open: &is_circuit_open_fn,
            health_signal: &health_fn,
            open_circuits_for_resolver: open_circuits.clone(),
            context_hold: None,
            context_hold_window: std::time::Duration::from_secs(1800),
        });

        Ok(crate::router::execution::ExplainResult {
            mode: exec_plan.mode,
            entries: exec_plan.entries,
            excluded: exec_plan.excluded,
            resolved: exec_plan.resolved,
        })
    }

    pub fn routing_v2_exec_enabled(&self) -> Result<bool> {
        self.db.routing_v2_exec_enabled()
    }

    pub fn set_routing_v2_exec_enabled(&self, on: bool) -> Result<()> {
        self.db.set_routing_v2_exec_enabled(on)
    }

    pub fn get_tool_routes(&self, tool: &str) -> Result<Option<crate::store::db::RoutesConfig>> {
        let canon = Self::canonical_tool_str(tool);
        self.db.get_tool_routes(canon)
    }

    pub fn set_tool_routes(
        &self,
        tool: &str,
        routes: &[String],
        model_override: Option<&str>,
        target_protocol: &str,
    ) -> Result<()> {
        let canon = Self::canonical_tool_str(tool);
        self.db
            .set_tool_routes(canon, routes, model_override, target_protocol)
    }

    /// Inspect tool-specific `tier_routes` and `model_overrides` relative to the tool's
    /// effective `tool_routes` after switching active provider to `active_id`.
    pub fn matrix_switch_notice(
        &self,
        tool: ToolKind,
        active_id: &str,
    ) -> Result<MatrixSwitchNotice> {
        let canon = tool.as_str();
        let active = active_id.trim();
        let state = crate::router::state::RoutingState::load(&self.db)?;
        let Some((routes, _, _)) = state.effective_routes_for_tool(Some(tool)) else {
            return Ok(MatrixSwitchNotice::default());
        };
        let route_set: std::collections::HashSet<&str> =
            routes.iter().map(String::as_str).collect();
        let alt = crate::router::resolver::alternate_tool_alias(canon);
        let matches_tool = |t: &str| t == canon || alt.is_some_and(|a| t == a);

        let mut tier_cells: std::collections::BTreeMap<
            crate::model_alias::Tier,
            (bool, std::collections::BTreeSet<String>),
        > = std::collections::BTreeMap::new();
        for ((t, tier), rows) in &state.tier_routes {
            if matches_tool(t) {
                let entry = tier_cells.entry(*tier).or_default();
                for r in rows {
                    if r.provider_id == "*" {
                        entry.0 = true;
                    } else {
                        entry.1.insert(r.provider_id.clone());
                    }
                }
            }
        }

        let mut override_cells: std::collections::BTreeMap<
            String,
            (bool, std::collections::BTreeSet<String>),
        > = std::collections::BTreeMap::new();
        for ((t, model), rows) in &state.overrides {
            if matches_tool(t) {
                let entry = override_cells.entry(model.clone()).or_default();
                for r in rows {
                    if r.provider_id == "*" {
                        entry.0 = true;
                    } else {
                        entry.1.insert(r.provider_id.clone());
                    }
                }
            }
        }

        let mut notice = MatrixSwitchNotice::default();
        let mut ignored: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        for (tier, (has_wildcard, pids)) in tier_cells {
            let mut in_route_others = Vec::new();
            let mut has_active = has_wildcard;
            for pid in pids {
                if !route_set.contains(pid.as_str()) {
                    ignored.insert(pid);
                } else if pid == active {
                    has_active = true;
                } else {
                    in_route_others.push(pid);
                }
            }
            if !has_active && !in_route_others.is_empty() {
                notice.shadowed_tiers.push((tier, in_route_others));
            }
        }

        for (model, (has_wildcard, pids)) in override_cells {
            let mut in_route_others = Vec::new();
            let mut has_active = has_wildcard;
            for pid in pids {
                if !route_set.contains(pid.as_str()) {
                    ignored.insert(pid);
                } else if pid == active {
                    has_active = true;
                } else {
                    in_route_others.push(pid);
                }
            }
            if !has_active && !in_route_others.is_empty() {
                notice.shadowed_overrides.push((model, in_route_others));
            }
        }

        notice.ignored_outside_providers = ignored.into_iter().collect();
        Ok(notice)
    }

    /// Compare Legacy vs v2 MatrixAuthoritative execution plans for distinct `(tool, model)`
    /// pairs seen in `request_logs` over the last `days`.
    pub fn route_exec_diff(
        &self,
        tool_filter: Option<&str>,
        days: u32,
    ) -> Result<Vec<ExecDiffEntry>> {
        let since = (time::OffsetDateTime::now_utc() - time::Duration::days(days as i64))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let logs = self.db.recent_request_logs(5000)?;
        let filter_canon = tool_filter.map(Self::canonical_tool_str);
        let mut pairs: std::collections::BTreeSet<(String, String)> =
            std::collections::BTreeSet::new();
        for l in logs {
            if l.ts < since {
                continue;
            }
            let Some(m) = l.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let t = Self::canonical_tool_str(&l.tool).to_string();
            if let Some(fc) = filter_canon {
                if t != fc {
                    continue;
                }
            }
            pairs.insert((t, m.to_string()));
        }

        let base_state = crate::router::state::RoutingState::load(&self.db)?;
        let mut legacy_val = base_state.clone();
        legacy_val.routing_v2_exec = false;
        let legacy_state = std::sync::Arc::new(legacy_val);
        let mut v2_val = base_state;
        v2_val.routing_v2_exec = true;
        let v2_state = std::sync::Arc::new(v2_val);

        let mut provider_map: std::collections::HashMap<(ToolKind, String), &Provider> =
            std::collections::HashMap::new();
        for p in &v2_state.providers {
            provider_map.insert((p.tool, p.id.clone()), p);
        }
        let router = crate::router::decision::DefaultRouter;
        let is_circuit_open_fn = |_: &Provider| false;
        let health_fn = |_: &str| None;

        let mut diffs = Vec::new();
        for (tool, model) in pairs {
            let parsed_tool = ToolKind::ALL.into_iter().find(|k| k.as_str() == tool);
            let (routes, model_override, _) = v2_state
                .effective_routes_for_tool(parsed_tool)
                .cloned()
                .unwrap_or_default();

            let legacy =
                crate::router::execution::build(crate::router::execution::ExecutionInput {
                    state: &legacy_state,
                    client_tool: parsed_tool,
                    endpoint: "messages",
                    raw_model: Some(&model),
                    session_id: None,
                    prompt_text: "",
                    routes: &routes,
                    route_models: &legacy_state.route_models,
                    model_override: model_override.as_deref(),
                    providers: &legacy_state.providers,
                    provider_map: &provider_map,
                    router: &router,
                    is_circuit_open: &is_circuit_open_fn,
                    health_signal: &health_fn,
                    open_circuits_for_resolver: Some(std::collections::HashSet::new()),
                    context_hold: None,
                    context_hold_window: std::time::Duration::from_secs(1800),
                });
            let v2 = crate::router::execution::build(crate::router::execution::ExecutionInput {
                state: &v2_state,
                client_tool: parsed_tool,
                endpoint: "messages",
                raw_model: Some(&model),
                session_id: None,
                prompt_text: "",
                routes: &routes,
                route_models: &v2_state.route_models,
                model_override: model_override.as_deref(),
                providers: &v2_state.providers,
                provider_map: &provider_map,
                router: &router,
                is_circuit_open: &is_circuit_open_fn,
                health_signal: &health_fn,
                open_circuits_for_resolver: Some(std::collections::HashSet::new()),
                context_hold: None,
                context_hold_window: std::time::Duration::from_secs(1800),
            });

            let legacy_seq: Vec<(String, Option<String>)> = legacy
                .entries
                .iter()
                .map(|e| (e.route_id.clone(), e.model_override.clone()))
                .collect();
            let v2_seq: Vec<(String, Option<String>)> = v2
                .entries
                .iter()
                .map(|e| (e.route_id.clone(), e.model_override.clone()))
                .collect();
            if legacy_seq != v2_seq {
                diffs.push(ExecDiffEntry {
                    tool,
                    model,
                    legacy: legacy_seq
                        .into_iter()
                        .map(|(p, m)| format!("{p}:{}", m.unwrap_or_else(|| "-".into())))
                        .collect(),
                    v2: v2_seq
                        .into_iter()
                        .map(|(p, m)| format!("{p}:{}", m.unwrap_or_else(|| "-".into())))
                        .collect(),
                });
            }
        }
        Ok(diffs)
    }

    /// Probe the running daemon's `/__xfade/status` endpoint to capture open circuits.
    /// Returns `None` if `daemon.json` is missing or the daemon is unreachable/unauthorized.
    pub fn runtime_snapshot(&self, timeout: std::time::Duration) -> Option<RuntimeSnapshot> {
        let cfg = crate::daemon::read(&self.data_dir)?;
        let token = cfg
            .auth_token
            .filter(|t| !t.is_empty())
            .or_else(|| {
                std::fs::read_to_string(crate::daemon::token_file_path(&self.data_dir)).ok()
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let status = crate::daemon_spawner::probe_status(cfg.port, token.as_deref(), timeout)?;
        let open_circuit_keys = status
            .circuits
            .into_iter()
            .filter(crate::proxy::status::circuit_dto_blocks_routing)
            .map(|c| c.provider_id)
            .collect();
        Some(RuntimeSnapshot { open_circuit_keys })
    }

    pub fn build_preset_plan(
        &self,
        preset_id: &str,
        tool: &str,
        replace: bool,
        replace_all: bool,
        target_provider: Option<&str>,
    ) -> Result<crate::router::plan::RoutePlan> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::build_preset_plan(
            &self.db,
            &providers,
            preset_id,
            canon,
            replace,
            replace_all,
            target_provider,
        )
    }

    pub fn suggest_route_plan(
        &self,
        tool: &str,
        strategy: crate::router::plan::SuggestStrategy,
    ) -> Result<crate::router::plan::RoutePlan> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::suggest_route_plan(&self.db, &providers, canon, strategy)
    }

    pub fn preview_route_plan(
        &self,
        plan: &crate::router::plan::RoutePlan,
        opts: &crate::router::plan::ApplyOptions,
    ) -> Result<crate::router::plan::PlanPreview> {
        let mut normalized = plan.clone();
        normalized.tool = Self::canonical_tool_str(&plan.tool).to_string();
        let providers = self.providers_for_tool(&normalized.tool)?;
        crate::router::plan::preview_route_plan(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            &normalized,
            opts,
        )
    }

    pub fn commit_route_plan(
        &self,
        plan: &crate::router::plan::RoutePlan,
        opts: &crate::router::plan::ApplyOptions,
    ) -> Result<crate::router::plan::CommitReceipt> {
        let mut normalized = plan.clone();
        normalized.tool = Self::canonical_tool_str(&plan.tool).to_string();
        let providers = self.providers_for_tool(&normalized.tool)?;
        crate::router::plan::commit_route_plan(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            &normalized,
            opts,
        )
    }

    pub fn list_model_overrides(
        &self,
        tool: Option<&str>,
    ) -> Result<Vec<crate::store::db::ModelOverrideRow>> {
        let canon = tool.map(Self::canonical_tool_str);
        self.db.list_model_overrides(canon)
    }

    pub fn undo_route_change(
        &self,
        tool: &str,
        snapshot_id: Option<&str>,
    ) -> Result<crate::router::plan::CommitReceipt> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::undo_route_change(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            canon,
            snapshot_id,
        )
    }
}
