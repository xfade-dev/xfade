use super::*;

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

    pub fn start_model_map(&mut self, core: &Core) {
        let (rows, models_merge) = Self::load_model_map_rows(core);
        let mut provider_choices = vec!["*".to_string()];
        for p in &self.providers {
            if !provider_choices.contains(&p.id) {
                provider_choices.push(p.id.clone());
            }
        }
        let runtime = core.runtime_snapshot(std::time::Duration::from_millis(150));
        let matrix = core
            .get_routing_matrix(self.tool.as_str(), runtime.as_ref())
            .ok();
        self.model_map = Some(ModelMapState {
            models_merge,
            selected_row: 0,
            rows,
            editing: None,
            provider_choices,
            template_picker: None,
            profile_picker: None,
            matrix,
            explain_overlay: None,
            suggest_overlay: None,
        });
        self.message = None;
    }

    pub fn model_map_next(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            if !mm.rows.is_empty() {
                mm.selected_row = (mm.selected_row + 1) % mm.rows.len();
            }
        }
    }

    pub fn model_map_prev(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            if !mm.rows.is_empty() {
                mm.selected_row = (mm.selected_row + mm.rows.len() - 1) % mm.rows.len();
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
    }

    pub fn model_map_start_edit(&mut self) {
        let Some((alias, provider_id, upstream_model)) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.rows.get(mm.selected_row).cloned())
        else {
            return;
        };
        let available_models = Self::models_for_provider_choice(&self.model_probes, &provider_id);
        if let Some(mm) = self.model_map.as_mut() {
            mm.editing = Some(ModelMapEdit {
                field: ModelMapField::UpstreamModel,
                alias,
                provider_id,
                upstream_model,
                available_models,
            });
        }
    }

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

    fn compute_template_preview(
        providers: &[Provider],
        model_probes: &HashMap<String, ModelProbeResult>,
        provider_choices: &[String],
        tpl: &xfade_core::model_map_templates::ModelMapTemplate,
        provider_idx: usize,
    ) -> Vec<xfade_core::model_map_templates::ResolvedTemplateRule> {
        let pid = provider_choices
            .get(provider_idx)
            .map(String::as_str)
            .unwrap_or("*");
        let target_provider = if pid == "*" {
            None
        } else {
            providers.iter().find(|p| p.id == pid)
        };
        let discovered = Self::models_for_provider_choice(model_probes, pid);
        xfade_core::model_map_templates::resolve_template_with_provider(
            tpl,
            target_provider,
            pid,
            &discovered,
        )
    }

    pub fn model_map_open_template(&mut self) {
        let templates = xfade_core::model_map_templates::all_templates();
        if templates.is_empty() {
            self.message = Some("No model map templates available".into());
            return;
        }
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
            &mm.provider_choices,
            &templates[0],
            provider_idx,
        );
        mm.profile_picker = None;
        mm.template_picker = Some(TemplatePickerState {
            templates,
            template_idx: 0,
            provider_idx,
            merge: false,
            preview,
        });
    }

    pub fn model_map_close_template(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.template_picker = None;
        }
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
                &mm.provider_choices,
                tpl,
                tp.provider_idx,
            );
        }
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

    pub fn model_map_template_sync(&mut self) {
        let res = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt.block_on(xfade_core::model_map_templates::sync_model_map_templates(
                None, false,
            )),
            Err(e) => {
                self.message = Some(format!("Sync failed: {e}"));
                return;
            }
        };
        match res {
            Ok(stats) => {
                let updated = xfade_core::model_map_templates::all_templates();
                if let Some(mm) = self.model_map.as_mut() {
                    if let Some(tp) = mm.template_picker.as_mut() {
                        tp.templates = updated;
                        if tp.template_idx >= tp.templates.len() {
                            tp.template_idx = 0;
                        }
                    }
                }
                self.model_map_template_refresh_preview();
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
        let Some(tp) = self
            .model_map
            .as_ref()
            .and_then(|mm| mm.template_picker.as_ref())
            .cloned()
        else {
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
        match core.db().apply_model_mappings_batch(&entries, !tp.merge) {
            Ok(count) => {
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                    mm.selected_row = 0;
                    mm.template_picker = None;
                }
                let tpl_id = tp
                    .templates
                    .get(tp.template_idx)
                    .map(|t| t.id.as_str())
                    .unwrap_or("template");
                let has_v2_routes = !core
                    .db()
                    .list_tier_routes(Some(self.tool.as_str()))
                    .unwrap_or_default()
                    .is_empty()
                    || !core
                        .db()
                        .list_tier_routes(Some("*"))
                        .unwrap_or_default()
                        .is_empty();
                let v2_note = if has_v2_routes {
                    "; note: v2 tier_routes active — use 'xfade route apply' to update v2 matrix"
                } else {
                    ""
                };
                self.message = Some(format!(
                    "Applied {count} rule(s) from '{tpl_id}' ({}){v2_note}",
                    if tp.merge { "merge" } else { "replace" }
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
            mm.profile_picker = Some(ProfilePickerState {
                profiles,
                selected,
                merge: false,
                saving_name: None,
            });
        }
    }

    pub fn model_map_close_profile(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.profile_picker = None;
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
                    mm.profile_picker = None;
                }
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
        if let Some(s) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
            .and_then(|pp| pp.saving_name.as_mut())
        {
            s.push(c);
        }
    }

    pub fn model_map_profile_save_backspace(&mut self) {
        if let Some(s) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.profile_picker.as_mut())
            .and_then(|pp| pp.saving_name.as_mut())
        {
            s.pop();
        }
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
        let runtime = core.runtime_snapshot(std::time::Duration::from_millis(150));
        let matrix = core
            .get_routing_matrix(self.tool.as_str(), runtime.as_ref())
            .ok();
        if let Some(mm) = self.model_map.as_mut() {
            mm.matrix = matrix;
        }
    }

    pub fn model_map_open_explain(&mut self, core: &Core) {
        let default_query = "claude-sonnet-5-5[1m]".to_string();
        let runtime = core.runtime_snapshot(std::time::Duration::from_millis(150));
        let result = core
            .explain_route(self.tool.as_str(), &default_query, runtime.as_ref())
            .ok();
        if let Some(mm) = self.model_map.as_mut() {
            mm.template_picker = None;
            mm.profile_picker = None;
            mm.suggest_overlay = None;
            mm.explain_overlay = Some(ExplainOverlayState {
                query: default_query,
                result,
            });
        }
    }

    pub fn model_map_close_explain(&mut self) {
        if let Some(mm) = self.model_map.as_mut() {
            mm.explain_overlay = None;
        }
    }

    pub fn model_map_explain_char(&mut self, core: &Core, c: char) {
        let tool_str = self.tool.as_str().to_string();
        if let Some(ex) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.explain_overlay.as_mut())
        {
            ex.query.push(c);
            ex.result = core.explain_route(&tool_str, &ex.query, None).ok();
        }
    }

    pub fn model_map_explain_backspace(&mut self, core: &Core) {
        let tool_str = self.tool.as_str().to_string();
        if let Some(ex) = self
            .model_map
            .as_mut()
            .and_then(|mm| mm.explain_overlay.as_mut())
        {
            ex.query.pop();
            ex.result = if ex.query.trim().is_empty() {
                None
            } else {
                core.explain_route(&tool_str, &ex.query, None).ok()
            };
        }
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
        if let Some(mm) = self.model_map.as_mut() {
            mm.template_picker = None;
            mm.profile_picker = None;
            mm.explain_overlay = None;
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
            self.message = Some("No suggested plan available (press c to refresh catalog)".into());
            return;
        };
        match core.commit_route_plan(&plan, &ApplyOptions::default()) {
            Ok(receipt) => {
                if let Some(mm) = self.model_map.as_mut() {
                    mm.suggest_overlay = None;
                }
                self.model_map_refresh_matrix(core);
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

    pub fn model_map_undo(&mut self, core: &Core) {
        match core.undo_route_change(self.tool.as_str(), None) {
            Ok(receipt) => {
                self.model_map_refresh_matrix(core);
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

    pub fn model_map_refresh_catalog(&mut self, core: &Core) {
        let res = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt.block_on(core.refresh_provider_catalog(None)),
            Err(e) => {
                self.message = Some(format!("Catalog refresh failed: {e}"));
                return;
            }
        };
        match res {
            Ok(report) => {
                self.model_map_refresh_matrix(core);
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

        self.routes_edit = Some(RoutesState {
            entries,
            selected_row: 0,
            editing_model: false,
            target_protocol,
            model_override,
        });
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
    }

    pub fn routes_finish_edit_model(&mut self) {
        if let Some(r) = self.routes_edit.as_mut() {
            r.editing_model = false;
        }
    }
}
