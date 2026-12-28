use super::*;

/// Which model field a picker commit writes back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPickerTarget {
    /// EditState::model
    Edit,
    /// AddState::model
    Add,
    /// ConfigState::model (global default)
    Config,
    /// ModelMapEdit::upstream_model
    ModelMapUpstream,
    /// RouteEntry::model of the selected row
    RouteModel,
    /// Directly edit a v2 Tier Matrix cell (tier, provider_id).
    MatrixCell {
        tier: xfade_core::model_alias::Tier,
        provider_id: String,
    },
    /// Legacy Override upstream model (commits directly to `model_mappings`).
    OverrideUpstream { alias: String, provider_id: String },
    /// Template preview row upstream model.
    TemplateRow { row_idx: usize },
    /// Unmatched quick-fix overlay row upstream model.
    UnmatchedFix { item_idx: usize },
}

/// Where a candidate model id came from, so the list can say how fresh it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateSource {
    /// In-memory /v1/models probe result from this session.
    Probed,
    /// Persisted provider_catalog row.
    Catalog,
    /// Model that answered 2xx in the recent request log.
    History,
    /// Already written in the provider's extra (model / models).
    Configured,
}

impl CandidateSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Probed => "probed",
            Self::Catalog => "catalog",
            Self::History => "2xx history",
            Self::Configured => "configured",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCandidate {
    pub id: String,
    pub source: CandidateSource,
    pub context_window: Option<u32>,
}

/// One selectable line: a candidate, or the typed query when it matches
/// nothing (keeps "type a custom model" available).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerRow {
    Candidate(usize),
    Custom(String),
}

/// Rows a PageUp/PageDown jumps in the picker list.
const PAGE_STEP: usize = 10;

#[derive(Debug, Clone)]
pub struct ModelPickerState {
    pub target: ModelPickerTarget,
    pub title: String,
    pub query: String,
    /// Index into ModelPickerState::rows.
    pub selected: usize,
    pub candidates: Vec<ModelCandidate>,
}

impl ModelPickerState {
    /// Visible rows for the current query: ranked candidates, plus a custom
    /// row when the query is not already one of them.
    pub fn rows(&self) -> Vec<PickerRow> {
        let mut rows: Vec<PickerRow> = filter_candidates(&self.candidates, &self.query)
            .into_iter()
            .map(PickerRow::Candidate)
            .collect();
        let q = self.query.trim();
        if !q.is_empty() && !self.candidates.iter().any(|c| c.id.eq_ignore_ascii_case(q)) {
            rows.push(PickerRow::Custom(q.to_string()));
        }
        rows
    }
}

/// Rank of query against candidate: 0 = prefix, 1 = substring,
/// 2 = ordered subsequence. None when it doesn't match at all.
fn match_rank(candidate: &str, query: &str) -> Option<u8> {
    let c = candidate.to_lowercase();
    let q = query.to_lowercase();
    if c.starts_with(&q) {
        return Some(0);
    }
    if c.contains(&q) {
        return Some(1);
    }
    let mut rest = c.chars();
    for qc in q.chars() {
        if !rest.any(|cc| cc == qc) {
            return None;
        }
    }
    Some(2)
}

/// Indices into candidates that match query, best match first. An empty query
/// keeps every candidate in its original order.
pub fn filter_candidates(candidates: &[ModelCandidate], query: &str) -> Vec<usize> {
    let q = query.trim();
    if q.is_empty() {
        return (0..candidates.len()).collect();
    }
    let mut ranked: Vec<(u8, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, c)| match_rank(&c.id, q).map(|rank| (rank, i)))
        .collect();
    // Stable: equal ranks keep the source order (probed before history).
    ranked.sort_by_key(|(rank, i)| (*rank, *i));
    ranked.into_iter().map(|(_, i)| i).collect()
}

/// Model ids already written in a provider's extra: the model shorthand,
/// `model_list`, and the models shapes the adapters read back (Pi/OMP write an
/// array of {id}, OpenCode writes an {id: {...}} map).
fn configured_model_ids(extra: &serde_json::Value) -> Vec<String> {
    xfade_core::adapters::model_ids(extra)
}

fn push_candidate(
    out: &mut Vec<ModelCandidate>,
    index: &mut HashMap<String, usize>,
    id: &str,
    source: CandidateSource,
    context_window: Option<u32>,
) {
    let id = id.trim();
    if id.is_empty() {
        return;
    }
    if let Some(&i) = index.get(id) {
        // First source wins; only fill in metadata the earlier one lacked.
        if out[i].context_window.is_none() {
            out[i].context_window = context_window;
        }
        return;
    }
    index.insert(id.to_string(), out.len());
    out.push(ModelCandidate {
        id: id.to_string(),
        source,
        context_window,
    });
}

impl App {
    pub fn is_model_picking(&self) -> bool {
        self.model_picker.is_some()
    }

    /// The model field under the cursor, as (target, provider scope, title).
    /// None when the focused field is not a model field.
    fn model_picker_target(&self) -> Option<(ModelPickerTarget, Option<String>, String)> {
        if let Some(e) = self.edit.as_ref() {
            if e.field != EditField::Model {
                return None;
            }
            return Some((
                ModelPickerTarget::Edit,
                Some(e.provider_id.clone()),
                format!("Select model · {}", e.provider_id),
            ));
        }
        if let Some(a) = self.add.as_ref() {
            if a.field != AddField::Model {
                return None;
            }
            let name = a.id.trim();
            let title = if name.is_empty() {
                "Select model · new provider".to_string()
            } else {
                format!("Select model · {name}")
            };
            return Some((ModelPickerTarget::Add, None, title));
        }
        if let Some(c) = self.config_edit.as_ref() {
            if c.field != ConfigField::Model {
                return None;
            }
            return Some((
                ModelPickerTarget::Config,
                None,
                "Select model · global default".to_string(),
            ));
        }
        if let Some(ed) = self.model_map.as_ref().and_then(|mm| mm.editing.as_ref()) {
            if ed.field != ModelMapField::UpstreamModel {
                return None;
            }
            let scope = (ed.provider_id != "*").then(|| ed.provider_id.clone());
            return Some((
                ModelPickerTarget::ModelMapUpstream,
                scope,
                format!("Select upstream · {} -> {}", ed.alias, ed.provider_id),
            ));
        }
        if let Some(r) = self.routes_edit.as_ref() {
            if !r.editing_model {
                return None;
            }
            let entry = r.entries.get(r.selected_row)?;
            return Some((
                ModelPickerTarget::RouteModel,
                Some(entry.provider_id.clone()),
                format!("Select model · route {}", entry.provider_id),
            ));
        }
        None
    }

    /// Candidates for one provider, or for every provider of the current tool
    /// when provider_id is None. Probed ids come first, then catalog-only rows,
    /// then models that only ever answered 2xx, then what the provider already
    /// has configured (Pi/OMP/OpenCode keep those in extra.models).
    pub(super) fn build_model_candidates(
        &self,
        core: &Core,
        provider_id: Option<&str>,
    ) -> Vec<ModelCandidate> {
        let mut out: Vec<ModelCandidate> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let tool_ids: HashSet<&str> = self.providers.iter().map(|p| p.id.as_str()).collect();

        let mut probe_ids: Vec<&String> = match provider_id {
            Some(pid) => self
                .model_probes
                .keys()
                .filter(|k| k.as_str() == pid)
                .collect(),
            None => self
                .model_probes
                .keys()
                .filter(|k| tool_ids.contains(k.as_str()))
                .collect(),
        };
        probe_ids.sort();
        for pid in probe_ids {
            if let Some(ModelProbeResult::Models(models)) = self.model_probes.get(pid) {
                for m in models {
                    push_candidate(&mut out, &mut index, m, CandidateSource::Probed, None);
                }
            }
        }

        if let Ok(rows) = core.db().list_provider_catalog(provider_id) {
            for row in rows {
                if provider_id.is_none() && !tool_ids.contains(row.provider_id.as_str()) {
                    continue;
                }
                push_candidate(
                    &mut out,
                    &mut index,
                    &row.model_id,
                    CandidateSource::Catalog,
                    row.context_window,
                );
            }
        }

        if let Ok(history) = core.db().list_successful_provider_models(30) {
            match provider_id {
                Some(pid) => {
                    for m in history.get(pid).into_iter().flatten() {
                        push_candidate(&mut out, &mut index, m, CandidateSource::History, None);
                    }
                }
                None => {
                    for (pid, models) in &history {
                        if !tool_ids.contains(pid.as_str()) {
                            continue;
                        }
                        for m in models {
                            push_candidate(&mut out, &mut index, m, CandidateSource::History, None);
                        }
                    }
                }
            }
        }

        for p in &self.providers {
            if provider_id.is_some_and(|pid| p.id != pid) {
                continue;
            }
            for id in configured_model_ids(&p.extra) {
                push_candidate(&mut out, &mut index, &id, CandidateSource::Configured, None);
            }
        }

        out
    }

    /// Open the picker with an explicit target, provider scope, and title.
    pub fn open_model_picker_for(
        &mut self,
        core: &Core,
        target: ModelPickerTarget,
        provider_id: Option<&str>,
        title: String,
    ) {
        let candidates = self.build_model_candidates(core, provider_id);
        self.model_picker = Some(ModelPickerState {
            target,
            title,
            query: String::new(),
            selected: 0,
            candidates,
        });
    }

    /// Open the picker for the focused model field. Returns false (and changes
    /// nothing) when the cursor isn't on a model field.
    pub fn open_model_picker(&mut self, core: &Core) -> bool {
        let Some((target, scope, title)) = self.model_picker_target() else {
            return false;
        };
        self.open_model_picker_for(core, target, scope.as_deref(), title);
        true
    }

    pub fn model_picker_close(&mut self) {
        self.model_picker = None;
    }

    pub fn model_picker_char(&mut self, c: char) {
        if let Some(p) = self.model_picker.as_mut() {
            p.query.push(c);
            p.selected = 0;
        }
    }

    /// Bracketed paste into the filter box (newlines are dropped so a pasted
    /// list doesn't smuggle line breaks into the query).
    pub fn model_picker_paste(&mut self, text: &str) {
        if let Some(p) = self.model_picker.as_mut() {
            p.query
                .extend(text.chars().filter(|c| *c != '\r' && *c != '\n'));
            p.selected = 0;
        }
    }

    pub fn model_picker_backspace(&mut self) {
        if let Some(p) = self.model_picker.as_mut() {
            p.query.pop();
            p.selected = 0;
        }
    }

    pub fn model_picker_clear_query(&mut self) {
        if let Some(p) = self.model_picker.as_mut() {
            p.query.clear();
            p.selected = 0;
        }
    }

    pub fn model_picker_step(&mut self, forward: bool) {
        let Some(len) = self.model_picker.as_ref().map(|p| p.rows().len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        if let Some(p) = self.model_picker.as_mut() {
            p.selected = if forward {
                (p.selected + 1).min(len - 1)
            } else {
                p.selected.saturating_sub(1)
            };
        }
    }

    pub fn model_picker_page(&mut self, forward: bool) {
        let Some(len) = self.model_picker.as_ref().map(|p| p.rows().len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        if let Some(p) = self.model_picker.as_mut() {
            p.selected = if forward {
                (p.selected + PAGE_STEP).min(len - 1)
            } else {
                p.selected.saturating_sub(PAGE_STEP)
            };
        }
    }

    /// Write the selected row into the field the picker was opened from and
    /// close it. A picker with no rows just closes.
    pub fn model_picker_commit(&mut self, core: &Core) {
        let Some(picker) = self.model_picker.as_ref() else {
            return;
        };
        let rows = picker.rows();
        let target = picker.target.clone();
        let value = match rows.get(picker.selected) {
            Some(PickerRow::Candidate(i)) => picker.candidates[*i].id.clone(),
            Some(PickerRow::Custom(s)) => s.clone(),
            None => {
                self.model_picker = None;
                return;
            }
        };
        self.model_picker = None;
        match target {
            ModelPickerTarget::Edit => {
                if let Some(e) = self.edit.as_mut() {
                    e.model = value;
                }
            }
            ModelPickerTarget::Add => {
                if let Some(a) = self.add.as_mut() {
                    a.model = value;
                }
            }
            ModelPickerTarget::Config => {
                if let Some(c) = self.config_edit.as_mut() {
                    c.model = value;
                }
            }
            ModelPickerTarget::ModelMapUpstream => {
                if let Some(ed) = self.model_map.as_mut().and_then(|mm| mm.editing.as_mut()) {
                    ed.upstream_model = value;
                }
            }
            ModelPickerTarget::RouteModel => {
                if let Some(r) = self.routes_edit.as_mut() {
                    if let Some(entry) = r.entries.get_mut(r.selected_row) {
                        entry.model = value;
                    }
                }
                self.refresh_explain_bar(core);
            }
            ModelPickerTarget::MatrixCell { tier, provider_id } => {
                self.model_map_commit_matrix_cell(core, tier, &provider_id, &value);
            }
            ModelPickerTarget::OverrideUpstream { alias, provider_id } => {
                match core
                    .db()
                    .set_model_mappings_batch(&alias, &[(provider_id.clone(), value.clone())])
                {
                    Ok(()) => {
                        let (rows, models_merge) = Self::load_model_map_rows(core);
                        if let Some(mm) = self.model_map.as_mut() {
                            let idx = rows
                                .iter()
                                .position(|(a, p, _)| a == &alias && p == &provider_id)
                                .unwrap_or(0);
                            mm.selected_row = idx;
                            mm.rules_cursor = RulesCursor::Override(idx);
                            mm.rows = rows;
                            mm.models_merge = models_merge;
                            mm.editing = None;
                        }
                        self.model_map_refresh_matrix(core);
                        self.refresh_explain_bar(core);
                        self.message =
                            Some(format!("Saved override: {alias} -> {provider_id}={value}"));
                    }
                    Err(e) => {
                        self.message = Some(format!("Error: {e}"));
                    }
                }
            }
            ModelPickerTarget::TemplateRow { row_idx } => {
                if let Some(tp) = self
                    .model_map
                    .as_mut()
                    .and_then(|mm| mm.template_picker.as_mut())
                {
                    if let Some(row) = tp.preview.get_mut(row_idx) {
                        row.upstream_model = value;
                        row.match_source = xfade_core::model_map_templates::MatchSource::ProbeExact;
                        tp.has_manual_edits = true;
                    }
                }
                self.model_map_template_refresh_plan(core);
            }
            ModelPickerTarget::UnmatchedFix { item_idx } => {
                if let Some(uf) = self
                    .model_map
                    .as_mut()
                    .and_then(|mm| mm.unmatched_overlay.as_mut())
                {
                    if let Some(item) = uf.items.get_mut(item_idx) {
                        item.upstream_model = value;
                    }
                }
            }
        }
        self.reset_cursor_to_end();
    }
}
