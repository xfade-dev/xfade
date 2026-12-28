use super::*;

pub(super) const MATRIX_MAX_VISIBLE_COLS: usize = 4;

fn compute_matrix_providers(
    matrix: Option<&xfade_core::router::plan::RoutingMatrixView>,
    providers: &[Provider],
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(m) = matrix {
        for p in &m.provider_order {
            if p != "*" && !out.contains(p) {
                out.push(p.clone());
            }
        }
    }
    for p in providers {
        if p.id != "*" && !out.contains(&p.id) {
            out.push(p.id.clone());
        }
    }
    out
}

fn clamp_matrix_offset(provider_idx: usize, offset: usize, total: usize) -> usize {
    if total <= MATRIX_MAX_VISIBLE_COLS {
        return 0;
    }
    let max_offset = total - MATRIX_MAX_VISIBLE_COLS;
    let mut next = offset.min(max_offset);
    if provider_idx < next {
        next = provider_idx;
    } else if provider_idx >= next + MATRIX_MAX_VISIBLE_COLS {
        next = provider_idx + 1 - MATRIX_MAX_VISIBLE_COLS;
    }
    next.min(max_offset)
}

impl App {
    pub(super) fn load_model_map_rows(core: &Core) -> (Vec<(String, String, String)>, bool) {
        let mappings = core.db().get_model_mappings().unwrap_or_default();
        let mut rows = Vec::new();
        for (alias, prov_map) in mappings {
            for (prov, upstream) in prov_map {
                rows.push((alias.clone(), prov, upstream));
            }
        }
        let merge = core.db().models_merge_enabled().unwrap_or(false);
        (rows, merge)
    }

    pub(super) fn hydrate_catalog_into_probes(&mut self, core: &Core) -> HashMap<String, i64> {
        let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
        let mut fetched_at: HashMap<String, i64> = HashMap::new();
        if let Ok(entries) = core.db().list_provider_catalog(None) {
            for row in entries {
                grouped
                    .entry(row.provider_id.clone())
                    .or_default()
                    .push(row.model_id);
                fetched_at
                    .entry(row.provider_id)
                    .and_modify(|ts| *ts = (*ts).max(row.fetched_at))
                    .or_insert(row.fetched_at);
            }
        }
        for (pid, models) in grouped {
            if models.is_empty() {
                continue;
            }
            let has_mem = matches!(
                self.model_probes.get(&pid),
                Some(ModelProbeResult::Models(m)) if !m.is_empty()
            );
            if !has_mem {
                self.model_probes
                    .insert(pid, ModelProbeResult::Models(models));
            }
        }
        fetched_at
    }

    pub fn start_model_map(&mut self, core: &Core) {
        let (rows, models_merge) = Self::load_model_map_rows(core);
        let mut provider_choices = vec!["*".to_string()];
        for p in &self.providers {
            if !provider_choices.contains(&p.id) {
                provider_choices.push(p.id.clone());
            }
        }
        let catalog_fetched_at = self.hydrate_catalog_into_probes(core);
        let history_models: HashMap<String, Vec<String>> = core
            .db()
            .list_successful_provider_models(30)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let runtime = self
            .runtime_snapshot
            .clone()
            .or_else(|| core.runtime_snapshot(std::time::Duration::from_millis(150)));
        if self.runtime_snapshot.is_none() {
            self.runtime_snapshot = runtime.clone();
        }
        let matrix = core
            .get_routing_matrix(self.tool.as_str(), runtime.as_ref())
            .ok();
        let matrix_providers = compute_matrix_providers(matrix.as_ref(), &self.providers);
        let initial_cursor = if matrix_providers.is_empty() && !rows.is_empty() {
            RulesCursor::Override(0)
        } else {
            RulesCursor::Matrix {
                tier_idx: 0,
                provider_idx: 0,
            }
        };
        let default_query = self.default_explain_query();
        let explain_result = core
            .explain_route(self.tool.as_str(), &default_query, runtime.as_ref())
            .ok();
        self.model_map = Some(ModelMapState {
            tab: ModelMapTab::Rules,
            actions_menu: None,
            rules_cursor: initial_cursor,
            matrix_col_offset: 0,
            matrix_providers,
            models_merge,
            selected_row: 0,
            rows,
            editing: None,
            provider_choices,
            history_models,
            catalog_fetched_at,
            template_picker: None,
            profile_picker: None,
            matrix,
            explain_bar: ExplainBarState {
                query: default_query,
                focused: false,
                result: explain_result,
            },
            suggest_overlay: None,
            unmatched_overlay: None,
        });
        self.explain_overlay = None;
        self.message = None;
    }

    pub fn default_explain_query(&self) -> String {
        if let Some(q) = self
            .last_explain_query
            .as_deref()
            .filter(|q| !q.trim().is_empty())
        {
            return q.to_string();
        }
        let configured = self
            .active_provider()
            .or_else(|| self.selected_provider())
            .and_then(|p| p.extra.get("model"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match self.tool {
            ToolKind::ClaudeCode => "claude-sonnet-5-5[1m]".to_string(),
            ToolKind::Codex => configured.unwrap_or("gpt-5.2-codex").to_string(),
            _ => configured.unwrap_or("claude-sonnet-5-5[1m]").to_string(),
        }
    }

    pub fn handle_terminal_resize(&mut self, height: u16) {
        self.last_term_height = height;
        if height < crate::tui::ui::explain_bar_min_height() {
            if let Some(mm) = self.model_map.as_mut() {
                mm.explain_bar.focused = false;
            }
            if let Some(r) = self.routes_edit.as_mut() {
                r.explain_bar.focused = false;
            }
        }
    }

    fn routes_draft_spec(
        r: &RoutesState,
    ) -> (Vec<String>, std::collections::BTreeMap<String, String>) {
        let enabled: Vec<String> = r
            .entries
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.provider_id.clone())
            .collect();
        let mut route_models = std::collections::BTreeMap::new();
        for e in &r.entries {
            let m = e.model.trim();
            if e.enabled && !m.is_empty() {
                route_models.insert(e.provider_id.clone(), m.to_string());
            }
        }
        (enabled, route_models)
    }

    pub fn refresh_explain_bar(&mut self, core: &Core) {
        self.sync_last_explain_query();
        let tool_str = self.tool.as_str().to_string();
        let snap = self.runtime_snapshot.as_ref();
        if let Some(mm) = self.model_map.as_mut() {
            let q = mm.explain_bar.query.trim().to_string();
            mm.explain_bar.result = if q.is_empty() {
                None
            } else {
                core.explain_route(&tool_str, &q, snap).ok()
            };
        }
        if let Some(r) = self.routes_edit.as_mut() {
            let q = r.explain_bar.query.trim().to_string();
            r.explain_bar.result = if q.is_empty() {
                None
            } else {
                let (enabled, route_models) = Self::routes_draft_spec(r);
                core.explain_route_with_draft(
                    &tool_str,
                    &q,
                    snap,
                    &enabled,
                    &route_models,
                    r.model_override.as_deref(),
                )
                .ok()
            };
        }
    }

    pub fn focus_explain_bar(&mut self, core: &Core, short_terminal: bool) {
        if short_terminal {
            let query = self
                .model_map
                .as_ref()
                .map(|mm| mm.explain_bar.query.clone())
                .or_else(|| {
                    self.routes_edit
                        .as_ref()
                        .map(|r| r.explain_bar.query.clone())
                })
                .unwrap_or_else(|| self.default_explain_query());
            self.open_explain_overlay_with_query(core, query);
            return;
        }
        if let Some(mm) = self.model_map.as_mut() {
            mm.explain_bar.focused = true;
        } else if let Some(r) = self.routes_edit.as_mut() {
            r.explain_bar.focused = true;
        }
        self.reset_cursor_to_end();
    }

    pub fn expand_explain_bar_to_overlay(&mut self, core: &Core) {
        let query = if let Some(mm) = self.model_map.as_mut() {
            mm.explain_bar.focused = false;
            mm.explain_bar.query.clone()
        } else if let Some(r) = self.routes_edit.as_mut() {
            r.explain_bar.focused = false;
            r.explain_bar.query.clone()
        } else {
            self.default_explain_query()
        };
        if !query.trim().is_empty() {
            self.last_explain_query = Some(query.clone());
        }
        self.open_explain_overlay_with_query(core, query);
    }

    pub fn open_explain_overlay_with_query(&mut self, core: &Core, query: String) {
        let snap = self
            .runtime_snapshot
            .clone()
            .or_else(|| core.runtime_snapshot(std::time::Duration::from_millis(150)));
        if self.runtime_snapshot.is_none() {
            self.runtime_snapshot = snap.clone();
        }
        let result = if query.trim().is_empty() {
            None
        } else if self.model_map.is_none() {
            if let Some(r) = self.routes_edit.as_ref() {
                let (enabled, route_models) = Self::routes_draft_spec(r);
                core.explain_route_with_draft(
                    self.tool.as_str(),
                    &query,
                    snap.as_ref(),
                    &enabled,
                    &route_models,
                    r.model_override.as_deref(),
                )
                .ok()
            } else {
                core.explain_route(self.tool.as_str(), &query, snap.as_ref())
                    .ok()
            }
        } else {
            core.explain_route(self.tool.as_str(), &query, snap.as_ref())
                .ok()
        };
        if !query.trim().is_empty() {
            self.last_explain_query = Some(query.clone());
        }
        if let Some(mm) = self.model_map.as_mut() {
            mm.suggest_overlay = None;
            mm.unmatched_overlay = None;
            mm.explain_bar.focused = false;
        }
        if let Some(r) = self.routes_edit.as_mut() {
            r.explain_bar.focused = false;
        }
        self.explain_overlay = Some(ExplainOverlayState { query, result });
        self.reset_cursor_to_end();
    }

    pub fn explain_bar_char(&mut self, core: &Core, c: char) {
        self.edit_char(c);
        self.sync_last_explain_query();
        self.refresh_explain_bar(core);
    }

    pub fn explain_bar_backspace(&mut self, core: &Core) {
        self.edit_backspace();
        self.sync_last_explain_query();
        self.refresh_explain_bar(core);
    }

    pub fn explain_bar_delete(&mut self, core: &Core) {
        self.edit_delete_forward();
        self.sync_last_explain_query();
        self.refresh_explain_bar(core);
    }

    pub fn explain_bar_clear(&mut self, core: &Core) {
        self.edit_clear_field();
        self.sync_last_explain_query();
        self.refresh_explain_bar(core);
    }

    fn sync_last_explain_query(&mut self) {
        if let Some(mm) = self.model_map.as_ref() {
            if mm.explain_bar.focused {
                let q = mm.explain_bar.query.trim();
                if !q.is_empty() {
                    self.last_explain_query = Some(q.to_string());
                }
            }
        }
        if let Some(r) = self.routes_edit.as_ref() {
            if r.explain_bar.focused {
                let q = r.explain_bar.query.trim();
                if !q.is_empty() {
                    self.last_explain_query = Some(q.to_string());
                }
            }
        }
    }

    pub fn model_map_rules_move_vert(&mut self, forward: bool) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let ovr_count = mm.rows.len();
        if mm.matrix_providers.is_empty() {
            if ovr_count == 0 {
                return;
            }
            let cur = match mm.rules_cursor {
                RulesCursor::Override(i) => i.min(ovr_count - 1),
                RulesCursor::Matrix { .. } => {
                    let idx = if forward { 0 } else { ovr_count - 1 };
                    mm.selected_row = idx;
                    mm.rules_cursor = RulesCursor::Override(idx);
                    return;
                }
            };
            let next = if forward {
                (cur + 1) % ovr_count
            } else {
                (cur + ovr_count - 1) % ovr_count
            };
            mm.selected_row = next;
            mm.rules_cursor = RulesCursor::Override(next);
            return;
        }
        let tier_count = xfade_core::model_alias::Tier::ALL.len();
        let total = tier_count + ovr_count;
        if total == 0 {
            return;
        }
        let cur_row = match mm.rules_cursor {
            RulesCursor::Matrix { tier_idx, .. } => tier_idx.min(tier_count - 1),
            RulesCursor::Override(i) => tier_count + i.min(ovr_count.saturating_sub(1)),
        };
        let next_row = if forward {
            (cur_row + 1) % total
        } else {
            (cur_row + total - 1) % total
        };
        if next_row < tier_count {
            let max_p = mm.matrix_providers.len().saturating_sub(1);
            let prov_idx = match mm.rules_cursor {
                RulesCursor::Matrix { provider_idx, .. } => provider_idx.min(max_p),
                RulesCursor::Override(_) => mm.matrix_col_offset.min(max_p),
            };
            mm.matrix_col_offset =
                clamp_matrix_offset(prov_idx, mm.matrix_col_offset, mm.matrix_providers.len());
            mm.rules_cursor = RulesCursor::Matrix {
                tier_idx: next_row,
                provider_idx: prov_idx,
            };
        } else {
            let idx = next_row - tier_count;
            mm.selected_row = idx;
            mm.rules_cursor = RulesCursor::Override(idx);
        }
    }

    pub fn model_map_rules_move_horiz(&mut self, forward: bool) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let n = mm.matrix_providers.len();
        if n == 0 {
            return;
        }
        if let RulesCursor::Matrix {
            tier_idx,
            provider_idx,
        } = mm.rules_cursor
        {
            let next_p = if forward {
                (provider_idx + 1) % n
            } else {
                (provider_idx + n - 1) % n
            };
            mm.rules_cursor = RulesCursor::Matrix {
                tier_idx,
                provider_idx: next_p,
            };
            mm.matrix_col_offset = clamp_matrix_offset(next_p, mm.matrix_col_offset, n);
        }
    }

    pub fn model_map_rules_enter(&mut self, core: &Core) {
        let target = match self.model_map.as_ref().map(|mm| {
            (
                mm.rules_cursor,
                mm.matrix_providers.clone(),
                mm.rows.clone(),
            )
        }) {
            Some((
                RulesCursor::Matrix {
                    tier_idx,
                    provider_idx,
                },
                provs,
                _,
            )) => {
                let Some(tier) = xfade_core::model_alias::Tier::ALL.get(tier_idx).copied() else {
                    return;
                };
                let Some(pid) = provs.get(provider_idx).cloned() else {
                    self.message = Some("No providers configured; press Esc and add one".into());
                    return;
                };
                let title = format!("Pick model · {} / {pid}", tier.as_str());
                let scope = pid.clone();
                (
                    ModelPickerTarget::MatrixCell {
                        tier,
                        provider_id: pid,
                    },
                    Some(scope),
                    title,
                )
            }
            Some((RulesCursor::Override(idx), _, rows)) => {
                let Some((alias, pid, _)) = rows.get(idx).cloned() else {
                    return;
                };
                let scope = (pid != "*").then(|| pid.clone());
                let title = format!("Pick upstream · {alias} -> {pid}");
                (
                    ModelPickerTarget::OverrideUpstream {
                        alias,
                        provider_id: pid,
                    },
                    scope,
                    title,
                )
            }
            None => return,
        };
        self.open_model_picker_for(core, target.0, target.1.as_deref(), target.2);
    }

    pub fn model_map_rules_delete(&mut self, core: &Core) {
        let Some((cursor, provs, rows)) = self.model_map.as_ref().map(|mm| {
            (
                mm.rules_cursor,
                mm.matrix_providers.clone(),
                mm.rows.clone(),
            )
        }) else {
            return;
        };
        match cursor {
            RulesCursor::Matrix {
                tier_idx,
                provider_idx,
            } => {
                let Some(tier) = xfade_core::model_alias::Tier::ALL.get(tier_idx).copied() else {
                    return;
                };
                let Some(pid) = provs.get(provider_idx) else {
                    return;
                };
                self.model_map_clear_matrix_cell(core, tier, pid);
            }
            RulesCursor::Override(idx) => {
                let Some((alias, provider_id, _)) = rows.get(idx).cloned() else {
                    return;
                };
                match core.db().remove_model_mapping(&alias, Some(&provider_id)) {
                    Ok(true) => {
                        let (rows, models_merge) = Self::load_model_map_rows(core);
                        if let Some(mm) = self.model_map.as_mut() {
                            mm.rows = rows;
                            mm.models_merge = models_merge;
                            if mm.rows.is_empty() {
                                mm.selected_row = 0;
                                mm.rules_cursor = RulesCursor::Matrix {
                                    tier_idx: xfade_core::model_alias::Tier::ALL.len() - 1,
                                    provider_idx: 0,
                                };
                            } else {
                                let clamped = idx.min(mm.rows.len() - 1);
                                mm.selected_row = clamped;
                                mm.rules_cursor = RulesCursor::Override(clamped);
                            }
                        }
                        self.model_map_refresh_matrix(core);
                        self.refresh_explain_bar(core);
                        self.message = Some(format!(
                            "Removed legacy override {alias} ({provider_id}) — Tier Matrix unchanged"
                        ));
                    }
                    Ok(false) => {
                        self.message = Some("Override not found".into());
                    }
                    Err(e) => {
                        self.message = Some(format!("Error: {e}"));
                    }
                }
            }
        }
    }

    pub fn model_map_commit_matrix_cell(
        &mut self,
        core: &Core,
        tier: xfade_core::model_alias::Tier,
        provider_id: &str,
        upstream_model: &str,
    ) {
        use xfade_core::router::plan::{
            ApplyOptions, ApplyScope, PlanOrigin, PlanRationale, RouteCellOp, RoutePlan,
        };
        let trimmed = upstream_model.trim();
        if trimmed.is_empty() || provider_id == "*" {
            self.message = Some("Select a concrete provider and upstream model".into());
            return;
        }
        let plan = RoutePlan {
            plan_version: 1,
            tool: self.tool.as_str().to_string(),
            scope: ApplyScope::PartialUpsert,
            origin: PlanOrigin::Manual,
            cell_ops: vec![RouteCellOp::Upsert {
                tier,
                provider_id: provider_id.to_string(),
                upstream_model: trimmed.to_string(),
                priority: None,
                weight: None,
            }],
            override_ops: Vec::new(),
            rationale: vec![PlanRationale {
                target: format!("{}/{}", tier.as_str(), provider_id),
                reason: "direct matrix edit".into(),
                confidence: 1.0,
            }],
        };
        match core.commit_route_plan(&plan, &ApplyOptions::default()) {
            Ok(receipt) => {
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Set {} / {} -> {} [undo: {}]",
                    tier.as_str(),
                    provider_id,
                    trimmed,
                    receipt.undo_snapshot_id
                ));
            }
            Err(e) => {
                self.message = Some(format!("Matrix update failed: {e}"));
            }
        }
    }

    pub fn model_map_clear_matrix_cell(
        &mut self,
        core: &Core,
        tier: xfade_core::model_alias::Tier,
        provider_id: &str,
    ) {
        use xfade_core::router::plan::{
            ApplyOptions, ApplyScope, PlanOrigin, PlanRationale, RouteCellOp, RoutePlan,
        };
        let has_cell = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.matrix.as_ref())
            .is_some_and(|m| {
                m.cells
                    .iter()
                    .any(|c| c.tier == tier && c.provider_id == provider_id)
            });
        if !has_cell {
            self.message = Some(format!(
                "Cell {} / {} is already empty",
                tier.as_str(),
                provider_id
            ));
            return;
        }
        let plan = RoutePlan {
            plan_version: 1,
            tool: self.tool.as_str().to_string(),
            scope: ApplyScope::PartialUpsert,
            origin: PlanOrigin::Manual,
            cell_ops: vec![RouteCellOp::Remove {
                tier,
                provider_id: provider_id.to_string(),
            }],
            override_ops: Vec::new(),
            rationale: vec![PlanRationale {
                target: format!("{}/{}", tier.as_str(), provider_id),
                reason: "direct matrix clear".into(),
                confidence: 1.0,
            }],
        };
        match core.commit_route_plan(&plan, &ApplyOptions::default()) {
            Ok(receipt) => {
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Cleared {} / {} [undo: {}]",
                    tier.as_str(),
                    provider_id,
                    receipt.undo_snapshot_id
                ));
            }
            Err(e) => {
                self.message = Some(format!("Matrix clear failed: {e}"));
            }
        }
    }

    pub fn model_map_open_unmatched_picker(&mut self, core: &Core) -> bool {
        let Some((idx, item)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.unmatched_overlay.as_ref())
            .and_then(|uf| {
                uf.items
                    .get(uf.selected)
                    .cloned()
                    .map(|it| (uf.selected, it))
            })
        else {
            return false;
        };
        let scope = (item.provider_id != "*").then(|| item.provider_id.clone());
        let title = format!("Pick model · {} -> {}", item.client_model, item.provider_id);
        self.open_model_picker_for(
            core,
            ModelPickerTarget::UnmatchedFix { item_idx: idx },
            scope.as_deref(),
            title,
        );
        true
    }

    pub fn model_map_switch_tab(&mut self, core: &Core, tab: ModelMapTab) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        mm.actions_menu = None;
        mm.editing = None;
        mm.suggest_overlay = None;
        mm.unmatched_overlay = None;
        mm.explain_bar.focused = false;
        self.explain_overlay = None;
        match tab {
            ModelMapTab::Rules => {
                mm.tab = ModelMapTab::Rules;
                mm.template_picker = None;
                mm.profile_picker = None;
            }
            ModelMapTab::Templates => {
                mm.profile_picker = None;
                if mm.template_picker.is_some() {
                    mm.tab = ModelMapTab::Templates;
                } else {
                    self.model_map_open_template();
                    self.model_map_template_refresh_plan(core);
                }
            }
            ModelMapTab::Profiles => {
                self.model_map_open_profile(core);
            }
        }
    }

    pub fn model_map_next_tab(&mut self, core: &Core) {
        let Some(cur) = self.model_map.as_ref().map(|mm| mm.tab) else {
            return;
        };
        let idx = ModelMapTab::ALL.iter().position(|t| *t == cur).unwrap_or(0);
        let next = ModelMapTab::ALL[(idx + 1) % ModelMapTab::ALL.len()];
        self.model_map_switch_tab(core, next);
    }

    pub fn model_map_prev_tab(&mut self, core: &Core) {
        let Some(cur) = self.model_map.as_ref().map(|mm| mm.tab) else {
            return;
        };
        let idx = ModelMapTab::ALL.iter().position(|t| *t == cur).unwrap_or(0);
        let prev = ModelMapTab::ALL[(idx + ModelMapTab::ALL.len() - 1) % ModelMapTab::ALL.len()];
        self.model_map_switch_tab(core, prev);
    }

    pub fn model_map_open_actions(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.actions_menu = Some(ActionsMenuState { selected: 0 });
        }
    }

    pub fn model_map_close_actions(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.actions_menu = None;
        }
    }

    pub fn model_map_actions_step(&mut self, forward: bool) {
        let len = self.model_map_actions_items().len();
        if len == 0 {
            return;
        }
        if let Some(menu) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.actions_menu.as_mut())
        {
            menu.selected = if forward {
                (menu.selected + 1) % len
            } else {
                (menu.selected + len - 1) % len
            };
        }
    }

    pub fn model_map_actions_items(&self) -> Vec<(ModelMapAction, String)> {
        let (unmatched, merge_on) = self
            .model_map
            .as_ref()
            .map(|mm| {
                let n = mm
                    .matrix
                    .as_ref()
                    .map(|m| m.recent_unmatched.len())
                    .unwrap_or(0);
                (n, mm.models_merge)
            })
            .unwrap_or((0, false));
        let merge_lbl = if merge_on { "ON" } else { "OFF" };
        vec![
            (
                ModelMapAction::FixUnmatched,
                format!("Fix unmatched models ({unmatched})"),
            ),
            (
                ModelMapAction::Explain,
                "Explain route resolution…".to_string(),
            ),
            (
                ModelMapAction::Suggest,
                "Auto-suggest routing plan".to_string(),
            ),
            (
                ModelMapAction::RefreshCatalog,
                "Refresh provider catalog".to_string(),
            ),
            (
                ModelMapAction::SyncTemplates,
                "Sync templates online".to_string(),
            ),
            (
                ModelMapAction::ToggleMerge,
                format!("Toggle models-merge: {merge_lbl}"),
            ),
            (ModelMapAction::Undo, "Undo last change".to_string()),
        ]
    }

    pub fn model_map_actions_run(&mut self, core: &Core) -> ModelMapKeyEffect {
        let selected = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.actions_menu.take())
            .map(|m| m.selected)
            .unwrap_or(0);
        let Some((action, _)) = self.model_map_actions_items().into_iter().nth(selected) else {
            return ModelMapKeyEffect::None;
        };
        match action {
            ModelMapAction::FixUnmatched => {
                self.model_map_switch_tab(core, ModelMapTab::Rules);
                self.model_map_open_unmatched_fix(core);
                ModelMapKeyEffect::None
            }
            ModelMapAction::Explain => {
                self.model_map_open_explain(core);
                ModelMapKeyEffect::None
            }
            ModelMapAction::Suggest => {
                self.model_map_open_suggest(core);
                ModelMapKeyEffect::None
            }
            ModelMapAction::RefreshCatalog => {
                if self.begin_catalog_refresh() {
                    ModelMapKeyEffect::RefreshCatalog
                } else {
                    ModelMapKeyEffect::None
                }
            }
            ModelMapAction::SyncTemplates => {
                if self.begin_template_sync() {
                    ModelMapKeyEffect::SyncTemplates
                } else {
                    ModelMapKeyEffect::None
                }
            }
            ModelMapAction::ToggleMerge => {
                self.model_map_toggle_merge(core);
                ModelMapKeyEffect::None
            }
            ModelMapAction::Undo => {
                self.model_map_undo(core);
                ModelMapKeyEffect::None
            }
        }
    }

    pub fn model_map_start_add(&mut self) {
        let default_provider = self
            .selected_provider()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "*".to_string());
        let available_models =
            Self::models_for_provider_choice(&self.model_probes, &default_provider);
        if let Some(mm) = self.model_map.as_mut() {
            mm.editing = Some(ModelMapEdit {
                field: ModelMapField::Alias,
                alias: String::new(),
                provider_id: default_provider,
                upstream_model: String::new(),
                available_models,
            });
        }
        self.reset_cursor_to_end();
    }

    #[cfg(test)]
    pub fn model_map_delete(&mut self, core: &Core) {
        let Some((alias, provider_id, _)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.rows.get(mm.selected_row).cloned())
        else {
            return;
        };
        match core.db().remove_model_mapping(&alias, Some(&provider_id)) {
            Ok(true) => {
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                    if mm.selected_row >= mm.rows.len() {
                        mm.selected_row = mm.rows.len().saturating_sub(1);
                    }
                }
                self.message = Some(format!("Removed mapping {alias} ({provider_id})"));
            }
            Ok(false) => {
                self.message = Some("Mapping not found".into());
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn model_map_toggle_merge(&mut self, core: &Core) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let next = !mm.models_merge;
        match core.db().set_models_merge_enabled(next) {
            Ok(()) => {
                mm.models_merge = next;
                self.refresh_explain_bar(core);
                self.message = Some(if next {
                    "models-merge: ON (aggregated /v1/models)".into()
                } else {
                    "models-merge: OFF (first-success passthrough)".into()
                });
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    fn sort_templates_for_tool(
        tool: ToolKind,
        templates: &mut [xfade_core::model_map_templates::ModelMapTemplate],
    ) {
        templates.sort_by_key(|t| {
            if t.client_tool == Some(tool) {
                0u8
            } else if t.client_tool.is_none() {
                1u8
            } else {
                2u8
            }
        });
    }

    fn effective_models_for_provider(
        model_probes: &HashMap<String, ModelProbeResult>,
        history_models: &HashMap<String, Vec<String>>,
        pid: &str,
    ) -> Vec<String> {
        if pid != "*" {
            if let Some(ModelProbeResult::Models(ms)) = model_probes.get(pid) {
                if !ms.is_empty() {
                    return ms.clone();
                }
            }
            if let Some(hist) = history_models.get(pid) {
                if !hist.is_empty() {
                    return hist.clone();
                }
            }
            return Vec::new();
        }
        Self::models_for_provider_choice(model_probes, "*")
    }

    fn effective_catalog_map(
        providers: &[Provider],
        model_probes: &HashMap<String, ModelProbeResult>,
        history_models: &HashMap<String, Vec<String>>,
    ) -> HashMap<String, Vec<String>> {
        let mut out = HashMap::new();
        for p in providers {
            let ms = Self::effective_models_for_provider(model_probes, history_models, &p.id);
            if !ms.is_empty() {
                out.insert(p.id.clone(), ms);
            }
        }
        out
    }

    fn compute_template_preview(
        providers: &[Provider],
        model_probes: &HashMap<String, ModelProbeResult>,
        history_models: &HashMap<String, Vec<String>>,
        provider_choices: &[String],
        tpl: &xfade_core::model_map_templates::ModelMapTemplate,
        provider_idx: usize,
    ) -> Vec<xfade_core::model_map_templates::ResolvedTemplateRule> {
        let pid = provider_choices
            .get(provider_idx)
            .map(String::as_str)
            .unwrap_or("*");
        if pid == "*" {
            let catalogs = Self::effective_catalog_map(providers, model_probes, history_models);
            return xfade_core::model_map_templates::resolve_template_auto_mix(
                tpl, providers, &catalogs,
            );
        }
        let target_provider = providers.iter().find(|p| p.id == pid);
        let discovered = Self::effective_models_for_provider(model_probes, history_models, pid);
        xfade_core::model_map_templates::resolve_template_with_provider(
            tpl,
            target_provider,
            pid,
            &discovered,
        )
    }

    fn build_template_route_plan(
        tool: ToolKind,
        tp: &TemplatePickerState,
        provider_choices: &[String],
    ) -> Option<xfade_core::router::plan::RoutePlan> {
        let tpl = tp.templates.get(tp.template_idx)?;
        let selected_provider = provider_choices
            .get(tp.provider_idx)
            .map(String::as_str)
            .unwrap_or("*");
        let fallback_tiers: Vec<xfade_core::model_alias::Tier> =
            tpl.rules.iter().map(|r| r.tier).collect();
        xfade_core::router::plan::build_plan_from_template_rules(
            tool.as_str(),
            &tpl.id,
            &tp.preview,
            &fallback_tiers,
            !tp.merge,
            selected_provider,
            tp.has_manual_edits,
        )
    }

    pub fn model_map_open_template(&mut self) {
        let mut templates = xfade_core::model_map_templates::all_templates();
        if templates.is_empty() {
            self.message = Some("No model map templates available".into());
            return;
        }
        Self::sort_templates_for_tool(self.tool, &mut templates);
        let default_pid = self
            .selected_provider()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "*".to_string());
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let provider_idx = mm
            .provider_choices
            .iter()
            .position(|p| p == &default_pid)
            .unwrap_or(0);
        let preview = Self::compute_template_preview(
            &self.providers,
            &self.model_probes,
            &mm.history_models,
            &mm.provider_choices,
            &templates[0],
            provider_idx,
        );
        mm.profile_picker = None;
        mm.suggest_overlay = None;
        mm.unmatched_overlay = None;
        mm.tab = ModelMapTab::Templates;
        self.explain_overlay = None;
        mm.template_picker = Some(TemplatePickerState {
            templates,
            template_idx: 0,
            provider_idx,
            merge: false,
            preview,
            focus: TemplateFocus::List,
            selected_row: None,
            has_manual_edits: false,
            force_manual: false,
            plan_preview: None,
        });
    }

    pub fn model_map_template_refresh_preview(&mut self) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let Some(tp) = mm.template_picker.as_mut() else {
            return;
        };
        if let Some(tpl) = tp.templates.get(tp.template_idx) {
            tp.preview = Self::compute_template_preview(
                &self.providers,
                &self.model_probes,
                &mm.history_models,
                &mm.provider_choices,
                tpl,
                tp.provider_idx,
            );
            tp.has_manual_edits = false;
            if tp.preview.is_empty() {
                tp.selected_row = None;
                tp.focus = TemplateFocus::List;
            } else if let Some(row) = tp.selected_row {
                if row >= tp.preview.len() {
                    tp.selected_row = Some(tp.preview.len() - 1);
                }
            }
        }
    }

    /// Refresh template preview after an async probe / catalog update without
    /// discarding manual row edits: when `has_manual_edits` is true, only
    /// previously unmatched/empty rows are filled from the fresh resolution.
    pub fn model_map_template_refresh_preview_preserve_manual(&mut self) {
        let has_manual = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.template_picker.as_ref())
            .is_some_and(|tp| tp.has_manual_edits);
        if !has_manual {
            self.model_map_template_refresh_preview();
            return;
        }
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let Some(tp) = mm.template_picker.as_mut() else {
            return;
        };
        let Some(tpl) = tp.templates.get(tp.template_idx) else {
            return;
        };
        let fresh = Self::compute_template_preview(
            &self.providers,
            &self.model_probes,
            &mm.history_models,
            &mm.provider_choices,
            tpl,
            tp.provider_idx,
        );
        for row in &mut tp.preview {
            let needs_fill = row.upstream_model.trim().is_empty()
                || row.match_source == xfade_core::model_map_templates::MatchSource::Unmatched;
            if !needs_fill {
                continue;
            }
            if let Some(updated) = fresh
                .iter()
                .find(|f| f.client_alias == row.client_alias && !f.upstream_model.trim().is_empty())
            {
                *row = updated.clone();
            }
        }
    }

    pub fn model_map_template_refresh_plan(&mut self, core: &Core) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let Some(tp) = mm.template_picker.as_mut() else {
            return;
        };
        let opts = xfade_core::router::plan::ApplyOptions {
            force_overwrite_manual: tp.force_manual,
            dry_run_days: 7,
        };
        tp.plan_preview = Self::build_template_route_plan(self.tool, tp, &mm.provider_choices)
            .and_then(|plan| core.preview_route_plan(&plan, &opts).ok());
    }

    pub fn model_map_template_step_tpl(&mut self, forward: bool) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let Some(tp) = mm.template_picker.as_mut() else {
            return;
        };
        if tp.templates.is_empty() {
            return;
        }
        let n = tp.templates.len();
        tp.template_idx = if forward {
            (tp.template_idx + 1) % n
        } else {
            (tp.template_idx + n - 1) % n
        };
        self.model_map_template_refresh_preview();
    }

    pub fn model_map_template_cycle_provider(&mut self, forward: bool) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let Some(tp) = mm.template_picker.as_mut() else {
            return;
        };
        if mm.provider_choices.is_empty() {
            return;
        }
        let n = mm.provider_choices.len();
        tp.provider_idx = if forward {
            (tp.provider_idx + 1) % n
        } else {
            (tp.provider_idx + n - 1) % n
        };
        self.model_map_template_refresh_preview();
    }

    pub fn model_map_template_toggle_mode(&mut self) {
        if let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        {
            tp.merge = !tp.merge;
        }
    }

    pub fn model_map_template_toggle_force(&mut self, core: Option<&Core>) {
        if let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        {
            tp.force_manual = !tp.force_manual;
        }
        if let Some(c) = core {
            self.model_map_template_refresh_plan(c);
        }
    }

    pub fn model_map_template_enter_row_focus(&mut self) {
        if let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        {
            if !tp.preview.is_empty() {
                tp.focus = TemplateFocus::Rows;
                if tp.selected_row.is_none() {
                    tp.selected_row = Some(0);
                }
            }
        }
    }

    pub fn model_map_template_open_row_picker(&mut self, core: &Core) -> bool {
        let Some((row_idx, row)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.template_picker.as_ref())
            .and_then(|tp| {
                let idx = tp.selected_row?;
                tp.preview.get(idx).cloned().map(|r| (idx, r))
            })
        else {
            return false;
        };
        let scope = (row.provider_id != "*").then(|| row.provider_id.clone());
        let title = format!("Pick model · {} ({})", row.client_alias, row.provider_id);
        self.open_model_picker_for(
            core,
            ModelPickerTarget::TemplateRow { row_idx },
            scope.as_deref(),
            title,
        );
        true
    }

    #[cfg(test)]
    pub fn model_map_template_toggle_focus(&mut self) {
        if let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        {
            if tp.focus == TemplateFocus::Rows || tp.preview.is_empty() {
                tp.focus = TemplateFocus::List;
                tp.selected_row = None;
            } else {
                tp.focus = TemplateFocus::Rows;
                tp.selected_row = Some(0);
            }
        }
    }

    pub fn model_map_template_exit_row_focus(&mut self) {
        if let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        {
            tp.focus = TemplateFocus::List;
            tp.selected_row = None;
        }
    }

    pub fn model_map_template_row_step(&mut self, forward: bool) {
        let Some(tp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.template_picker.as_mut())
        else {
            return;
        };
        if tp.preview.is_empty() {
            tp.selected_row = None;
            return;
        }
        let cur = tp.selected_row.unwrap_or(0);
        let n = tp.preview.len();
        tp.selected_row = Some(if forward {
            (cur + 1) % n
        } else {
            (cur + n - 1) % n
        });
    }

    #[cfg(test)]
    pub fn model_map_template_row_cycle_model(&mut self, core: Option<&Core>, forward: bool) {
        {
            let Some(mm) = self.model_map.as_mut() else {
                return;
            };
            let Some(tp) = mm.template_picker.as_mut() else {
                return;
            };
            let Some(row_idx) = tp.selected_row else {
                return;
            };
            let Some(tpl) = tp.templates.get(tp.template_idx) else {
                return;
            };
            let Some(cur_row) = tp.preview.get(row_idx) else {
                return;
            };
            let Some(rule) = tpl
                .rules
                .iter()
                .find(|r| r.client_alias == cur_row.client_alias)
            else {
                return;
            };
            let discovered = Self::effective_models_for_provider(
                &self.model_probes,
                &mm.history_models,
                &cur_row.provider_id,
            );
            let mut candidates =
                xfade_core::model_map_templates::candidate_models_for_rule(tpl, rule, &discovered);
            if !cur_row.upstream_model.is_empty() && !candidates.contains(&cur_row.upstream_model) {
                candidates.insert(0, cur_row.upstream_model.clone());
            }
            if candidates.is_empty() {
                self.message = Some(format!(
                    "No probed models for '{}'; press p to probe",
                    cur_row.provider_id
                ));
                return;
            }
            let pos = candidates
                .iter()
                .position(|m| m == &cur_row.upstream_model)
                .map(|i| {
                    if forward {
                        (i + 1) % candidates.len()
                    } else {
                        (i + candidates.len() - 1) % candidates.len()
                    }
                })
                .unwrap_or(0);
            let next_model = candidates[pos].clone();
            if let Some(mut_row) = tp.preview.get_mut(row_idx) {
                mut_row.upstream_model = next_model;
                mut_row.match_source = xfade_core::model_map_templates::MatchSource::ProbeExact;
                tp.has_manual_edits = true;
            }
        }
        if let Some(c) = core {
            self.model_map_template_refresh_plan(c);
        }
    }

    pub fn model_map_template_row_cycle_provider(&mut self, core: Option<&Core>, forward: bool) {
        {
            let Some(mm) = self.model_map.as_mut() else {
                return;
            };
            let Some(tp) = mm.template_picker.as_mut() else {
                return;
            };
            let Some(row_idx) = tp.selected_row else {
                return;
            };
            let concrete: Vec<String> = mm
                .provider_choices
                .iter()
                .filter(|p| p.as_str() != "*")
                .cloned()
                .collect();
            if concrete.is_empty() {
                return;
            }
            let Some(tpl) = tp.templates.get(tp.template_idx) else {
                return;
            };
            let Some(cur_row) = tp.preview.get(row_idx) else {
                return;
            };
            let pos = concrete
                .iter()
                .position(|p| p == &cur_row.provider_id)
                .map(|i| {
                    if forward {
                        (i + 1) % concrete.len()
                    } else {
                        (i + concrete.len() - 1) % concrete.len()
                    }
                })
                .unwrap_or(0);
            let next_pid = concrete[pos].clone();
            let target_provider = self.providers.iter().find(|p| p.id == next_pid);
            let discovered = Self::effective_models_for_provider(
                &self.model_probes,
                &mm.history_models,
                &next_pid,
            );
            let resolved_all = xfade_core::model_map_templates::resolve_template_with_provider(
                tpl,
                target_provider,
                &next_pid,
                &discovered,
            );
            let updated_rule = resolved_all
                .into_iter()
                .find(|r| r.client_alias == cur_row.client_alias);
            if let Some(mut_row) = tp.preview.get_mut(row_idx) {
                if let Some(u) = updated_rule {
                    *mut_row = u;
                } else {
                    mut_row.provider_id = next_pid;
                }
                tp.has_manual_edits = true;
            }
        }
        if let Some(c) = core {
            self.model_map_template_refresh_plan(c);
        }
    }

    pub fn model_map_template_row_clear(&mut self, core: Option<&Core>) {
        {
            let Some(tp) = self
                .model_map
                .as_mut()
                .and_then(|mm| mm.template_picker.as_mut())
            else {
                return;
            };
            let Some(row_idx) = tp.selected_row else {
                return;
            };
            if let Some(r) = tp.preview.get_mut(row_idx) {
                r.upstream_model.clear();
                r.match_source = xfade_core::model_map_templates::MatchSource::Unmatched;
                tp.has_manual_edits = true;
            }
        }
        if let Some(c) = core {
            self.model_map_template_refresh_plan(c);
        }
    }

    pub fn begin_template_sync(&mut self) -> bool {
        if self.template_syncing {
            self.message = Some("Template sync already running…".into());
            return false;
        }
        self.template_syncing = true;
        self.message = Some("Syncing model map templates…".into());
        true
    }

    pub fn apply_template_sync_result(
        &mut self,
        core: &Core,
        res: std::result::Result<xfade_core::model_map_templates::TemplateSyncResult, String>,
    ) {
        self.template_syncing = false;
        match res {
            Ok(stats) => {
                let mut updated = xfade_core::model_map_templates::all_templates();
                Self::sort_templates_for_tool(self.tool, &mut updated);
                if let Some(mm) = self.model_map.as_mut() {
                    if let Some(tp) = mm.template_picker.as_mut() {
                        tp.templates = updated;
                        if tp.template_idx >= tp.templates.len() {
                            tp.template_idx = 0;
                        }
                    }
                }
                self.model_map_template_refresh_preview();
                self.model_map_template_refresh_plan(core);
                self.message = Some(format!(
                    "Synced {} template(s) ({} models inspected)",
                    stats.templates_updated, stats.models_inspected
                ));
            }
            Err(e) => {
                self.message = Some(format!("Template sync failed: {e}"));
            }
        }
    }

    pub fn model_map_template_apply(&mut self, core: &Core) {
        let Some((tp, provider_choices)) = self.model_map.as_ref().and_then(|mm| {
            mm.template_picker
                .as_ref()
                .map(|tp| (tp.clone(), mm.provider_choices.clone()))
        }) else {
            return;
        };
        let entries: Vec<(String, String, String)> = tp
            .preview
            .iter()
            .filter(|r| !r.upstream_model.trim().is_empty())
            .map(|r| {
                (
                    r.client_alias.clone(),
                    r.provider_id.clone(),
                    r.upstream_model.clone(),
                )
            })
            .collect();
        if !tp.merge && entries.is_empty() {
            self.message =
                Some("0 rules resolved; press p to probe models, or switch to Merge".into());
            return;
        }
        let tpl_id = tp
            .templates
            .get(tp.template_idx)
            .map(|t| t.id.as_str())
            .unwrap_or("template");
        let mode_str = if tp.merge { "merge" } else { "replace" };

        let opts = xfade_core::router::plan::ApplyOptions {
            force_overwrite_manual: tp.force_manual,
            dry_run_days: 7,
        };
        let mut undo_note = String::new();
        let mut skipped_manual = 0usize;
        if let Some(plan) = Self::build_template_route_plan(self.tool, &tp, &provider_choices) {
            match core.commit_route_plan(&plan, &opts) {
                Ok(receipt) => {
                    undo_note = format!(" [undo: {}]", receipt.undo_snapshot_id);
                    skipped_manual = receipt.skipped_manual_cells;
                }
                Err(e) => {
                    self.model_map_template_refresh_plan(core);
                    self.message = Some(format!("Apply failed: {e}"));
                    return;
                }
            }
        }

        match core.db().apply_model_mappings_batch(&entries, !tp.merge) {
            Ok(count) => {
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                    mm.selected_row = 0;
                    mm.rules_cursor = RulesCursor::Matrix {
                        tier_idx: 0,
                        provider_idx: 0,
                    };
                    mm.template_picker = None;
                    mm.tab = ModelMapTab::Rules;
                }
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                let skipped_note = if skipped_manual > 0 {
                    format!(", {skipped_manual} manual kept")
                } else {
                    String::new()
                };
                self.message = Some(format!(
                    "Applied {count} rule(s) from '{tpl_id}' ({mode_str}{skipped_note}){undo_note}"
                ));
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn model_map_open_profile(&mut self, core: &Core) {
        let profiles = match core.db().list_model_map_profiles() {
            Ok(p) => p,
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
                return;
            }
        };
        let selected = profiles.iter().position(|p| p.is_active).unwrap_or(0);
        if let Some(mm) = self.model_map.as_mut() {
            mm.template_picker = None;
            mm.suggest_overlay = None;
            mm.unmatched_overlay = None;
            mm.tab = ModelMapTab::Profiles;
            self.explain_overlay = None;
            mm.profile_picker = Some(ProfilePickerState {
                profiles,
                selected,
                merge: false,
                saving_name: None,
            });
        }
    }

    pub fn model_map_profile_step(&mut self, forward: bool) {
        if let Some(pp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
        {
            if pp.profiles.is_empty() {
                return;
            }
            let n = pp.profiles.len();
            pp.selected = if forward {
                (pp.selected + 1) % n
            } else {
                (pp.selected + n - 1) % n
            };
        }
    }

    pub fn model_map_profile_toggle_mode(&mut self) {
        if let Some(pp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
        {
            pp.merge = !pp.merge;
        }
    }

    pub fn model_map_profile_switch(&mut self, core: &Core) {
        let Some((name, merge)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.profile_picker.as_ref())
            .and_then(|pp| {
                pp.profiles
                    .get(pp.selected)
                    .map(|p| (p.name.clone(), pp.merge))
            })
        else {
            return;
        };
        match core.db().switch_model_map_profile(&name, !merge) {
            Ok(count) => {
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                    mm.selected_row = 0;
                    mm.rules_cursor = RulesCursor::Matrix {
                        tier_idx: 0,
                        provider_idx: 0,
                    };
                    mm.profile_picker = None;
                    mm.tab = ModelMapTab::Rules;
                }
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Switched to profile '{name}' ({count} rule(s), {})",
                    if merge { "merge" } else { "replace" }
                ));
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn model_map_profile_start_save(&mut self) {
        if let Some(pp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
        {
            pp.saving_name = Some(String::new());
        }
        self.reset_cursor_to_end();
    }

    pub fn model_map_profile_cancel_save(&mut self) {
        if let Some(pp) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
        {
            pp.saving_name = None;
        }
    }

    pub fn model_map_profile_save_char(&mut self, c: char) {
        self.edit_char(c);
    }

    pub fn model_map_profile_save_backspace(&mut self) {
        self.edit_backspace();
    }

    pub fn model_map_profile_commit_save(&mut self, core: &Core) {
        let Some(name) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
            .and_then(|pp| pp.saving_name.take())
        else {
            return;
        };
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            self.message = Some("Profile name cannot be empty".into());
            return;
        }
        match core.db().save_model_map_profile(&trimmed, "", None) {
            Ok(()) => {
                if let Ok(profiles) = core.db().list_model_map_profiles() {
                    let sel = profiles.iter().position(|p| p.name == trimmed).unwrap_or(0);
                    if let Some(pp) = self
                        .model_map
                        .as_mut()
                        .and_then(|mm| mm.profile_picker.as_mut())
                    {
                        pp.profiles = profiles;
                        pp.selected = sel;
                    }
                }
                self.message = Some(format!("Saved profile '{trimmed}'"));
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn model_map_profile_delete(&mut self, core: &Core) {
        let Some(name) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.profile_picker.as_ref())
            .and_then(|pp| pp.profiles.get(pp.selected).map(|p| p.name.clone()))
        else {
            return;
        };
        match core.db().delete_model_map_profile(&name) {
            Ok(true) => {
                if let Ok(profiles) = core.db().list_model_map_profiles() {
                    if let Some(pp) = self
                        .model_map
                        .as_mut()
                        .and_then(|mm| mm.profile_picker.as_mut())
                    {
                        pp.profiles = profiles;
                        if pp.selected >= pp.profiles.len() {
                            pp.selected = pp.profiles.len().saturating_sub(1);
                        }
                    }
                }
                self.message = Some(format!("Deleted profile '{name}'"));
            }
            Ok(false) => {
                self.message = Some("Profile not found".into());
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn model_map_refresh_matrix(&mut self, core: &Core) {
        let catalog_fetched_at = self.hydrate_catalog_into_probes(core);
        let history_models: HashMap<String, Vec<String>> = core
            .db()
            .list_successful_provider_models(30)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let runtime = self
            .runtime_snapshot
            .clone()
            .or_else(|| core.runtime_snapshot(std::time::Duration::from_millis(150)));
        if self.runtime_snapshot.is_none() {
            self.runtime_snapshot = runtime.clone();
        }
        let matrix = core
            .get_routing_matrix(self.tool.as_str(), runtime.as_ref())
            .ok();
        let matrix_providers = compute_matrix_providers(matrix.as_ref(), &self.providers);
        if let Some(mm) = self.model_map.as_mut() {
            mm.matrix = matrix;
            mm.matrix_providers = matrix_providers;
            let max_p = mm.matrix_providers.len().saturating_sub(1);
            if let RulesCursor::Matrix {
                tier_idx,
                provider_idx,
            } = mm.rules_cursor
            {
                if mm.matrix_providers.is_empty() && !mm.rows.is_empty() {
                    let idx = mm.selected_row.min(mm.rows.len() - 1);
                    mm.selected_row = idx;
                    mm.rules_cursor = RulesCursor::Override(idx);
                    mm.matrix_col_offset = 0;
                } else {
                    let clamped_p = provider_idx.min(max_p);
                    mm.rules_cursor = RulesCursor::Matrix {
                        tier_idx,
                        provider_idx: clamped_p,
                    };
                    mm.matrix_col_offset = clamp_matrix_offset(
                        clamped_p,
                        mm.matrix_col_offset,
                        mm.matrix_providers.len(),
                    );
                }
            } else {
                mm.matrix_col_offset = clamp_matrix_offset(
                    mm.matrix_col_offset,
                    mm.matrix_col_offset,
                    mm.matrix_providers.len(),
                );
            }
            mm.catalog_fetched_at = catalog_fetched_at;
            mm.history_models = history_models;
        }
    }

    pub fn model_map_open_explain(&mut self, core: &Core) {
        let query = self.default_explain_query();
        self.open_explain_overlay_with_query(core, query);
    }

    pub fn model_map_close_explain(&mut self) {
        self.explain_overlay = None;
    }

    pub fn model_map_refresh_explain(&mut self, core: &Core) {
        let tool_str = self.tool.as_str().to_string();
        let snap = self.runtime_snapshot.as_ref();
        let routes_draft = if self.model_map.is_none() {
            self.routes_edit.as_ref().map(|r| {
                let (enabled, route_models) = Self::routes_draft_spec(r);
                (enabled, route_models, r.model_override.clone())
            })
        } else {
            None
        };
        if let Some(ex) = self.explain_overlay.as_mut() {
            ex.result = if ex.query.trim().is_empty() {
                None
            } else if let Some((ref enabled, ref route_models, ref ovr)) = routes_draft {
                core.explain_route_with_draft(
                    &tool_str,
                    &ex.query,
                    snap,
                    enabled,
                    route_models,
                    ovr.as_deref(),
                )
                .ok()
            } else {
                core.explain_route(&tool_str, &ex.query, snap).ok()
            };
            if let Some(mm) = self.model_map.as_mut() {
                mm.explain_bar.query = ex.query.clone();
                mm.explain_bar.result = ex.result.clone();
            }
            if let Some(r) = self.routes_edit.as_mut() {
                r.explain_bar.query = ex.query.clone();
                r.explain_bar.result = ex.result.clone();
            }
            if !ex.query.trim().is_empty() {
                self.last_explain_query = Some(ex.query.clone());
            }
        }
    }

    pub fn model_map_explain_char(&mut self, core: &Core, c: char) {
        self.edit_char(c);
        self.model_map_refresh_explain(core);
    }

    pub fn model_map_explain_backspace(&mut self, core: &Core) {
        self.edit_backspace();
        self.model_map_refresh_explain(core);
    }

    pub fn model_map_explain_delete(&mut self, core: &Core) {
        self.edit_delete_forward();
        self.model_map_refresh_explain(core);
    }

    pub fn model_map_explain_clear(&mut self, core: &Core) {
        self.edit_clear_field();
        self.model_map_refresh_explain(core);
    }

    pub fn model_map_open_suggest(&mut self, core: &Core) {
        use xfade_core::router::plan::{ApplyOptions, SuggestStrategy};
        let strategies = vec![
            SuggestStrategy::CostFirst,
            SuggestStrategy::QualityFirst,
            SuggestStrategy::LocalFastCloudFlagship,
        ];
        let plan = core
            .suggest_route_plan(self.tool.as_str(), strategies[0])
            .ok();
        let preview = plan
            .as_ref()
            .and_then(|p| core.preview_route_plan(p, &ApplyOptions::default()).ok());
        self.explain_overlay = None;
        if let Some(mm) = self.model_map.as_mut() {
            mm.tab = ModelMapTab::Rules;
            mm.template_picker = None;
            mm.profile_picker = None;
            mm.unmatched_overlay = None;
            mm.suggest_overlay = Some(SuggestOverlayState {
                strategy_idx: 0,
                strategies,
                plan,
                preview,
            });
        }
    }

    pub fn model_map_close_suggest(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.suggest_overlay = None;
        }
    }

    pub fn model_map_suggest_cycle_strategy(&mut self, core: &Core) {
        use xfade_core::router::plan::ApplyOptions;
        let tool_str = self.tool.as_str().to_string();
        if let Some(sg) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.suggest_overlay.as_mut())
        {
            sg.strategy_idx = (sg.strategy_idx + 1) % sg.strategies.len();
            let strat = sg.strategies[sg.strategy_idx];
            sg.plan = core.suggest_route_plan(&tool_str, strat).ok();
            sg.preview = sg
                .plan
                .as_ref()
                .and_then(|p| core.preview_route_plan(p, &ApplyOptions::default()).ok());
        }
    }

    pub fn model_map_suggest_commit(&mut self, core: &Core) {
        use xfade_core::router::plan::ApplyOptions;
        let plan = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.suggest_overlay.as_ref())
            .and_then(|sg| sg.plan.clone());
        let Some(plan) = plan else {
            self.message =
                Some("No suggested plan available (x → Refresh provider catalog)".into());
            return;
        };
        match core.commit_route_plan(&plan, &ApplyOptions::default()) {
            Ok(receipt) => {
                if let Some(mm) = self.model_map.as_mut() {
                    mm.suggest_overlay = None;
                }
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Committed {} suggested cell(s) [undo: {}]",
                    receipt.applied_cells, receipt.undo_snapshot_id
                ));
            }
            Err(e) => {
                self.message = Some(format!("Suggest commit failed: {e}"));
            }
        }
    }

    fn candidates_for_unmatched_provider(
        model_probes: &HashMap<String, ModelProbeResult>,
        history_models: &HashMap<String, Vec<String>>,
        provider_id: &str,
        inferred_tier: Option<xfade_core::model_alias::Tier>,
    ) -> Vec<String> {
        let mut raw =
            Self::effective_models_for_provider(model_probes, history_models, provider_id);
        if raw.is_empty() {
            return raw;
        }
        if let Some(target_tier) = inferred_tier {
            raw.sort_by_key(|m| {
                let t = xfade_core::model_alias::normalize_model("*", m).inferred_tier;
                if t == Some(target_tier) {
                    0u8
                } else {
                    1u8
                }
            });
        }
        raw
    }

    pub fn model_map_open_unmatched_fix(&mut self, core: &Core) {
        let unmatched = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.matrix.as_ref())
            .map(|m| m.recent_unmatched.clone())
            .unwrap_or_else(|| {
                core.db()
                    .list_recent_unmatched_models(7)
                    .unwrap_or_default()
            });
        if unmatched.is_empty() {
            self.message = Some("No unmatched models in the last 7 days".into());
            return;
        }
        let default_provider = self
            .active_provider()
            .or_else(|| self.selected_provider())
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "*".to_string());
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let items: Vec<UnmatchedFixItem> = unmatched
            .into_iter()
            .map(|u| {
                let norm = xfade_core::model_alias::normalize_model(self.tool.as_str(), &u.model);
                let cands = Self::candidates_for_unmatched_provider(
                    &self.model_probes,
                    &mm.history_models,
                    &default_provider,
                    norm.inferred_tier,
                );
                let upstream_model = cands.first().cloned().unwrap_or_default();
                UnmatchedFixItem {
                    client_model: u.model,
                    count: u.count,
                    inferred_tier: norm.inferred_tier,
                    provider_id: default_provider.clone(),
                    upstream_model,
                    candidate_models: cands,
                }
            })
            .collect();
        mm.tab = ModelMapTab::Rules;
        mm.template_picker = None;
        mm.profile_picker = None;
        mm.suggest_overlay = None;
        self.explain_overlay = None;
        mm.unmatched_overlay = Some(UnmatchedFixOverlayState {
            items,
            selected: 0,
            as_override: false,
        });
    }

    pub fn model_map_close_unmatched_fix(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.unmatched_overlay = None;
        }
    }

    pub fn model_map_unmatched_step(&mut self, forward: bool) {
        if let Some(uf) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.unmatched_overlay.as_mut())
        {
            if uf.items.is_empty() {
                return;
            }
            let n = uf.items.len();
            uf.selected = if forward {
                (uf.selected + 1) % n
            } else {
                (uf.selected + n - 1) % n
            };
        }
    }

    pub fn model_map_unmatched_toggle_mode(&mut self) {
        if let Some(uf) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.unmatched_overlay.as_mut())
        {
            uf.as_override = !uf.as_override;
        }
    }

    pub fn model_map_unmatched_cycle_model(&mut self, forward: bool) {
        let Some(uf) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.unmatched_overlay.as_mut())
        else {
            return;
        };
        let Some(item) = uf.items.get_mut(uf.selected) else {
            return;
        };
        if item.candidate_models.is_empty() {
            self.message = Some(format!(
                "No probed models for '{}'; press x → Refresh provider catalog",
                item.provider_id
            ));
            return;
        }
        let pos = item
            .candidate_models
            .iter()
            .position(|m| m == &item.upstream_model)
            .map(|i| {
                if forward {
                    (i + 1) % item.candidate_models.len()
                } else {
                    (i + item.candidate_models.len() - 1) % item.candidate_models.len()
                }
            })
            .unwrap_or(0);
        item.upstream_model = item.candidate_models[pos].clone();
    }

    pub fn model_map_unmatched_cycle_provider(&mut self, forward: bool) {
        let Some(mm) = self.model_map.as_mut() else {
            return;
        };
        let choices: Vec<String> = mm
            .provider_choices
            .iter()
            .filter(|p| p.as_str() != "*")
            .cloned()
            .collect();
        if choices.is_empty() {
            return;
        }
        let Some(uf) = mm.unmatched_overlay.as_mut() else {
            return;
        };
        let Some(item) = uf.items.get_mut(uf.selected) else {
            return;
        };
        let pos = choices
            .iter()
            .position(|p| p == &item.provider_id)
            .map(|i| {
                if forward {
                    (i + 1) % choices.len()
                } else {
                    (i + choices.len() - 1) % choices.len()
                }
            })
            .unwrap_or(0);
        let next_pid = choices[pos].clone();
        let cands = Self::candidates_for_unmatched_provider(
            &self.model_probes,
            &mm.history_models,
            &next_pid,
            item.inferred_tier,
        );
        item.upstream_model = cands.first().cloned().unwrap_or_default();
        item.provider_id = next_pid;
        item.candidate_models = cands;
    }

    pub fn model_map_unmatched_commit(&mut self, core: &Core) {
        use xfade_core::router::plan::{
            ApplyOptions, ApplyScope, OverrideOp, PlanOrigin, PlanRationale, RouteCellOp, RoutePlan,
        };
        let Some((item, as_override)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.unmatched_overlay.as_ref())
            .and_then(|uf| {
                uf.items
                    .get(uf.selected)
                    .cloned()
                    .map(|i| (i, uf.as_override))
            })
        else {
            return;
        };
        if item.upstream_model.trim().is_empty() || item.provider_id == "*" {
            self.message = Some("Select a concrete provider and upstream model first".into());
            return;
        }

        let (cell_ops, override_ops) = match (as_override, item.inferred_tier) {
            (false, Some(tier)) => (
                vec![RouteCellOp::Upsert {
                    tier,
                    provider_id: item.provider_id.clone(),
                    upstream_model: item.upstream_model.clone(),
                    priority: None,
                    weight: None,
                }],
                Vec::new(),
            ),
            _ => (
                Vec::new(),
                vec![OverrideOp::Upsert {
                    client_model: item.client_model.clone(),
                    provider_id: item.provider_id.clone(),
                    upstream_model: item.upstream_model.clone(),
                    priority: None,
                }],
            ),
        };
        let plan = RoutePlan {
            plan_version: 1,
            tool: self.tool.as_str().to_string(),
            scope: ApplyScope::PartialUpsert,
            origin: PlanOrigin::Manual,
            cell_ops,
            override_ops,
            rationale: vec![PlanRationale {
                target: item.client_model.clone(),
                reason: "unmatched quick-fix".into(),
                confidence: 1.0,
            }],
        };
        match core.commit_route_plan(&plan, &ApplyOptions::default()) {
            Ok(receipt) => {
                let _ = core.db().set_model_mapping(
                    &item.client_model,
                    &item.provider_id,
                    &item.upstream_model,
                );
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                    if let Some(uf) = mm.unmatched_overlay.as_mut() {
                        uf.items.retain(|it| it.client_model != item.client_model);
                        if uf.items.is_empty() {
                            mm.unmatched_overlay = None;
                        } else if uf.selected >= uf.items.len() {
                            uf.selected = uf.items.len() - 1;
                        }
                    }
                }
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Mapped {} -> {}/{} [undo: {}]",
                    item.client_model,
                    item.provider_id,
                    item.upstream_model,
                    receipt.undo_snapshot_id
                ));
            }
            Err(e) => {
                self.message = Some(format!("Quick-fix failed: {e}"));
            }
        }
    }

    pub fn model_map_undo(&mut self, core: &Core) {
        match core.undo_route_change(self.tool.as_str(), None) {
            Ok(receipt) => {
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!(
                    "Undone route change ({} cell(s) restored)",
                    receipt.applied_cells
                ));
            }
            Err(e) => {
                self.message = Some(format!("Undo failed: {e}"));
            }
        }
    }

    pub fn begin_catalog_refresh(&mut self) -> bool {
        if self.catalog_refreshing {
            self.message = Some("Catalog refresh already running…".into());
            return false;
        }
        self.catalog_refreshing = true;
        self.message = Some("Refreshing provider catalog…".into());
        true
    }

    pub fn apply_catalog_refresh_result(
        &mut self,
        core: &Core,
        res: std::result::Result<xfade_core::service::CatalogRefreshReport, String>,
    ) {
        self.catalog_refreshing = false;
        match res {
            Ok(report) => {
                self.model_map_refresh_matrix(core);
                self.model_map_template_refresh_preview_preserve_manual();
                self.model_map_template_refresh_plan(core);
                self.refresh_explain_bar(core);
                let errs = report
                    .providers
                    .iter()
                    .filter(|p| p.error.is_some())
                    .count();
                if errs > 0 {
                    self.message = Some(format!(
                        "Refreshed {} catalog model(s) ({errs} provider(s) failed)",
                        report.total_models
                    ));
                } else {
                    self.message = Some(format!(
                        "Refreshed {} catalog model(s)",
                        report.total_models
                    ));
                }
            }
            Err(e) => {
                self.message = Some(format!("Catalog refresh failed: {e}"));
            }
        }
    }

    pub fn start_routes(&mut self, core: &Core) {
        let (existing_routes, model_override, target_protocol) = core
            .db()
            .get_routes()
            .ok()
            .flatten()
            // Default to "chat" when no route config exists yet; subsequent saves preserve DB value.
            .unwrap_or_else(|| (Vec::new(), None, "chat".to_string()));
        let route_models = core.db().get_route_models().unwrap_or_default();

        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        for rid in &existing_routes {
            if seen.insert(rid.clone()) {
                entries.push(RouteEntry {
                    provider_id: rid.clone(),
                    enabled: true,
                    model: route_models.get(rid).cloned().unwrap_or_default(),
                    available_models: Self::models_for_provider_choice(&self.model_probes, rid),
                });
            }
        }
        for p in &self.providers {
            if seen.insert(p.id.clone()) {
                entries.push(RouteEntry {
                    provider_id: p.id.clone(),
                    enabled: false,
                    model: route_models.get(&p.id).cloned().unwrap_or_default(),
                    available_models: Self::models_for_provider_choice(&self.model_probes, &p.id),
                });
            }
        }

        let default_query = self.default_explain_query();
        let snap = self
            .runtime_snapshot
            .clone()
            .or_else(|| core.runtime_snapshot(std::time::Duration::from_millis(150)));
        if self.runtime_snapshot.is_none() {
            self.runtime_snapshot = snap.clone();
        }
        let mut draft_state = RoutesState {
            entries,
            selected_row: 0,
            editing_model: false,
            target_protocol,
            model_override,
            explain_bar: ExplainBarState {
                query: default_query.clone(),
                focused: false,
                result: None,
            },
        };
        let (enabled, draft_route_models) = Self::routes_draft_spec(&draft_state);
        draft_state.explain_bar.result = core
            .explain_route_with_draft(
                self.tool.as_str(),
                &default_query,
                snap.as_ref(),
                &enabled,
                &draft_route_models,
                draft_state.model_override.as_deref(),
            )
            .ok();
        self.routes_edit = Some(draft_state);
        self.explain_overlay = None;
        self.message = None;
    }

    pub fn routes_next(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if !r.entries.is_empty() {
                r.selected_row = (r.selected_row + 1) % r.entries.len();
            }
        }
    }

    pub fn routes_prev(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if !r.entries.is_empty() {
                r.selected_row = (r.selected_row + r.entries.len() - 1) % r.entries.len();
            }
        }
    }

    pub fn routes_toggle_selected(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if let Some(entry) = r.entries.get_mut(r.selected_row) {
                entry.enabled = !entry.enabled;
            }
        }
    }

    pub fn routes_move_up(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if r.selected_row > 0 && r.selected_row < r.entries.len() {
                r.entries.swap(r.selected_row, r.selected_row - 1);
                r.selected_row -= 1;
            }
        }
    }

    pub fn routes_move_down(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if r.selected_row + 1 < r.entries.len() {
                r.entries.swap(r.selected_row, r.selected_row + 1);
                r.selected_row += 1;
            }
        }
    }

    pub fn routes_start_edit_model(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            if !r.entries.is_empty() {
                r.editing_model = true;
            }
        }
        self.reset_cursor_to_end();
    }

    pub fn routes_finish_edit_model(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            r.editing_model = false;
        }
    }
}
