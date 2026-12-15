use super::picker::{filter_candidates, ModelCandidate, PickerRow};
use super::*;

/// Rows a PageUp/PageDown jumps in the multi-select list.
const PAGE_STEP: usize = 10;

/// Multi-select overlay for a provider's model list (Ctrl+L in the add/edit
/// form). The single Model field stays the default; everything ticked here is
/// written to extra.model_list and registered with the tool.
#[derive(Debug, Clone)]
pub struct ModelListState {
    pub title: String,
    pub query: String,
    /// Index into ModelListState::rows.
    pub selected: usize,
    pub candidates: Vec<ModelCandidate>,
    /// Ticked ids, in the order they were ticked.
    pub chosen: Vec<String>,
}

impl ModelListState {
    /// Visible rows for the current query, plus a custom row when the query
    /// isn't already one of the candidates.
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

    pub fn is_chosen(&self, id: &str) -> bool {
        self.chosen.iter().any(|c| c == id)
    }
}

impl App {
    pub fn is_model_listing(&self) -> bool {
        self.model_list.is_some()
    }

    /// Open the multi-select list for the add/edit form. Returns false (and
    /// changes nothing) when neither form is open or the tool is single-model.
    pub fn open_model_list(&mut self, core: &Core) -> bool {
        if !self.tool.supports_model_list() {
            return false;
        }
        let (scope, title, chosen) = if let Some(e) = self.edit.as_ref() {
            (
                Some(e.provider_id.clone()),
                format!("Models · {}", e.provider_id),
                e.model_list.clone(),
            )
        } else if let Some(a) = self.add.as_ref() {
            let name = a.id.trim();
            let title = if name.is_empty() {
                "Models · new provider".to_string()
            } else {
                format!("Models · {name}")
            };
            (None, title, a.model_list.clone())
        } else {
            return false;
        };
        let candidates = self.build_model_candidates(core, scope.as_deref());
        self.model_list = Some(ModelListState {
            title,
            query: String::new(),
            selected: 0,
            candidates,
            chosen,
        });
        true
    }

    pub fn model_list_close(&mut self) {
        self.model_list = None;
    }

    pub fn model_list_char(&mut self, c: char) {
        if let Some(l) = self.model_list.as_mut() {
            l.query.push(c);
            l.selected = 0;
        }
    }

    pub fn model_list_paste(&mut self, text: &str) {
        if let Some(l) = self.model_list.as_mut() {
            l.query
                .extend(text.chars().filter(|c| *c != '\r' && *c != '\n'));
            l.selected = 0;
        }
    }

    pub fn model_list_backspace(&mut self) {
        if let Some(l) = self.model_list.as_mut() {
            l.query.pop();
            l.selected = 0;
        }
    }

    pub fn model_list_clear_query(&mut self) {
        if let Some(l) = self.model_list.as_mut() {
            l.query.clear();
            l.selected = 0;
        }
    }

    pub fn model_list_step(&mut self, forward: bool) {
        let Some(len) = self.model_list.as_ref().map(|l| l.rows().len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        if let Some(l) = self.model_list.as_mut() {
            l.selected = if forward {
                (l.selected + 1).min(len - 1)
            } else {
                l.selected.saturating_sub(1)
            };
        }
    }

    pub fn model_list_page(&mut self, forward: bool) {
        let Some(len) = self.model_list.as_ref().map(|l| l.rows().len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        if let Some(l) = self.model_list.as_mut() {
            l.selected = if forward {
                (l.selected + PAGE_STEP).min(len - 1)
            } else {
                l.selected.saturating_sub(PAGE_STEP)
            };
        }
    }

    /// Tick / untick the row under the cursor.
    pub fn model_list_toggle(&mut self) {
        let Some(list) = self.model_list.as_ref() else {
            return;
        };
        let rows = list.rows();
        let id = match rows.get(list.selected) {
            Some(PickerRow::Candidate(i)) => list.candidates[*i].id.clone(),
            Some(PickerRow::Custom(s)) => s.clone(),
            None => return,
        };
        if let Some(l) = self.model_list.as_mut() {
            match l.chosen.iter().position(|c| *c == id) {
                Some(pos) => {
                    l.chosen.remove(pos);
                }
                None => l.chosen.push(id),
            }
        }
    }

    /// Tick every candidate currently visible under the filter. The custom row
    /// (the typed filter itself) is skipped: "tick all glm-*" must not also
    /// register the filter text as a model id.
    pub fn model_list_select_visible(&mut self) {
        let Some(list) = self.model_list.as_ref() else {
            return;
        };
        let ids: Vec<String> = list
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                PickerRow::Candidate(i) => Some(list.candidates[i].id.clone()),
                PickerRow::Custom(_) => None,
            })
            .collect();
        if let Some(l) = self.model_list.as_mut() {
            for id in ids {
                if !l.chosen.contains(&id) {
                    l.chosen.push(id);
                }
            }
        }
    }

    pub fn model_list_clear_selection(&mut self) {
        if let Some(l) = self.model_list.as_mut() {
            l.chosen.clear();
        }
    }

    /// Write the ticked ids into the form that opened the list and close it.
    /// Some adapters (OpenClaw) refuse a provider without a default model, so
    /// when `Model` is blank — and the add form has no global default to
    /// inherit — the first ticked id becomes the default.
    pub fn model_list_commit(&mut self) {
        let Some(list) = self.model_list.take() else {
            return;
        };
        let fill_default = if let Some(e) = self.edit.as_mut() {
            e.model_list = list.chosen.clone();
            e.model.trim().is_empty()
        } else if let Some(a) = self.add.as_mut() {
            a.model_list = list.chosen.clone();
            a.model.trim().is_empty() && a.global_model.is_none()
        } else {
            return;
        };
        if fill_default {
            if let Some(first) = list.chosen.first() {
                if let Some(e) = self.edit.as_mut() {
                    e.model = first.clone();
                } else if let Some(a) = self.add.as_mut() {
                    a.model = first.clone();
                }
            }
        }
        self.reset_cursor_to_end();
    }
}
