use super::*;

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn insert_char_at(s: &mut String, cursor: &mut usize, c: char) {
    let len = s.chars().count();
    let idx = (*cursor).min(len);
    let byte = char_to_byte_idx(s, idx);
    s.insert(byte, c);
    *cursor = idx + 1;
}

fn insert_str_at(s: &mut String, cursor: &mut usize, text: &str, digits_only: bool) {
    let clean: String = text
        .chars()
        .filter(|c| *c != '\r' && *c != '\n' && (!digits_only || c.is_ascii_digit()))
        .collect();
    if clean.is_empty() {
        return;
    }
    let len = s.chars().count();
    let idx = (*cursor).min(len);
    let byte = char_to_byte_idx(s, idx);
    s.insert_str(byte, &clean);
    *cursor = idx + clean.chars().count();
}

fn remove_char_before(s: &mut String, cursor: &mut usize) {
    let len = s.chars().count();
    let idx = (*cursor).min(len);
    if idx == 0 {
        return;
    }
    let start = char_to_byte_idx(s, idx - 1);
    let end = char_to_byte_idx(s, idx);
    s.replace_range(start..end, "");
    *cursor = idx - 1;
}

fn remove_char_at(s: &mut String, cursor: &mut usize) {
    let len = s.chars().count();
    let idx = (*cursor).min(len);
    if idx >= len {
        return;
    }
    let start = char_to_byte_idx(s, idx);
    let end = char_to_byte_idx(s, idx + 1);
    s.replace_range(start..end, "");
    *cursor = idx;
}

impl App {
    fn focused_text_mut(&mut self) -> Option<(&mut String, bool)> {
        if let Some(e) = self.edit.as_mut() {
            return match e.field {
                EditField::BaseUrl => Some((&mut e.base_url, false)),
                EditField::Model => Some((&mut e.model, false)),
                EditField::ApiKey => Some((&mut e.api_key, false)),
                EditField::Protocol => None,
            };
        }
        if let Some(a) = self.add.as_mut() {
            return match a.field {
                AddField::Id => Some((&mut a.id, false)),
                AddField::BaseUrl => Some((&mut a.base_url, false)),
                AddField::Model => Some((&mut a.model, false)),
                AddField::ApiKey => Some((&mut a.api_key, false)),
                AddField::Protocol | AddField::Official => None,
            };
        }
        if let Some(config) = self.config_edit.as_mut() {
            return match config.field {
                ConfigField::BaseUrl => Some((&mut config.base_url, false)),
                ConfigField::Model => Some((&mut config.model, false)),
                ConfigField::TtftTimeout => Some((&mut config.ttft_timeout_secs, true)),
                ConfigField::IdleTimeout => Some((&mut config.idle_timeout_secs, true)),
                ConfigField::ApiKey => Some((&mut config.api_key, false)),
                ConfigField::Secrets | ConfigField::Api | ConfigField::RequireClientToken => None,
            };
        }
        if let Some(exp) = self.explain_overlay.as_mut() {
            return Some((&mut exp.query, false));
        }
        if let Some(mm) = self.model_map.as_mut() {
            if mm.explain_bar.focused {
                return Some((&mut mm.explain_bar.query, false));
            }
            if let Some(ed) = mm.editing.as_mut() {
                return match ed.field {
                    ModelMapField::Alias => Some((&mut ed.alias, false)),
                    ModelMapField::UpstreamModel => Some((&mut ed.upstream_model, false)),
                    ModelMapField::Provider => None,
                };
            }
            if let Some(pp) = mm.profile_picker.as_mut() {
                if let Some(name) = pp.saving_name.as_mut() {
                    return Some((name, false));
                }
            }
        }
        if let Some(r) = self.routes_edit.as_mut() {
            if r.explain_bar.focused {
                return Some((&mut r.explain_bar.query, false));
            }
            if r.editing_model {
                if let Some(entry) = r.entries.get_mut(r.selected_row) {
                    return Some((&mut entry.model, false));
                }
            }
        }
        None
    }

    fn focused_uses_left_right_choice(&self) -> bool {
        if let Some(e) = self.edit.as_ref() {
            return matches!(e.field, EditField::Protocol)
                || (e.field == EditField::Model && !e.available_models.is_empty());
        }
        if let Some(a) = self.add.as_ref() {
            return matches!(a.field, AddField::Protocol | AddField::Official)
                || (a.field == AddField::Model && !a.available_models.is_empty());
        }
        if let Some(c) = self.config_edit.as_ref() {
            return matches!(
                c.field,
                ConfigField::Secrets | ConfigField::Api | ConfigField::RequireClientToken
            );
        }
        if let Some(mm) = self.model_map.as_ref() {
            if let Some(ed) = mm.editing.as_ref() {
                return matches!(ed.field, ModelMapField::Provider)
                    || (ed.field == ModelMapField::UpstreamModel
                        && !ed.available_models.is_empty());
            }
        }
        if let Some(r) = self.routes_edit.as_ref() {
            if r.editing_model {
                return r
                    .entries
                    .get(r.selected_row)
                    .is_some_and(|e| !e.available_models.is_empty());
            }
        }
        false
    }

    pub fn reset_cursor_to_end(&mut self) {
        self.text_cursor = match self.focused_text_mut() {
            Some((s, _)) => s.chars().count(),
            None => 0,
        };
    }

    pub fn edit_cursor_home(&mut self) {
        self.text_cursor = 0;
    }

    pub fn edit_cursor_end(&mut self) {
        self.reset_cursor_to_end();
    }

    pub fn edit_cursor_left(&mut self) {
        if let Some((s, _)) = self.focused_text_mut() {
            let len = s.chars().count();
            self.text_cursor = self.text_cursor.min(len).saturating_sub(1);
        }
    }

    pub fn edit_cursor_right(&mut self) {
        if let Some((s, _)) = self.focused_text_mut() {
            let len = s.chars().count();
            self.text_cursor = (self.text_cursor + 1).min(len);
        }
    }

    pub fn edit_delete_forward(&mut self) {
        let mut cur = self.text_cursor;
        if let Some((s, _)) = self.focused_text_mut() {
            remove_char_at(s, &mut cur);
        }
        self.text_cursor = cur;
    }

    pub fn edit_clear_field(&mut self) {
        if let Some((s, _)) = self.focused_text_mut() {
            s.clear();
            self.text_cursor = 0;
        }
    }

    pub fn edit_paste(&mut self, text: &str) {
        let mut cur = self.text_cursor;
        if let Some((s, digits_only)) = self.focused_text_mut() {
            insert_str_at(s, &mut cur, text, digits_only);
            self.text_cursor = cur;
        }
    }

    pub fn edit_left(&mut self) {
        if self.focused_uses_left_right_choice() {
            self.edit_cycle(false);
        } else {
            self.edit_cursor_left();
        }
    }

    pub fn edit_right(&mut self) {
        if self.focused_uses_left_right_choice() {
            self.edit_cycle(true);
        } else {
            self.edit_cursor_right();
        }
    }

    pub fn edit_char(&mut self, c: char) {
        if let Some(e) = self.edit.as_mut() {
            if e.field == EditField::Protocol {
                if c == ' ' {
                    e.protocol = cycle_choice(&PROTOCOL_CHOICES[1..], &e.protocol, true);
                }
                return;
            }
        } else if let Some(a) = self.add.as_mut() {
            match a.field {
                AddField::Protocol => {
                    if c == ' ' {
                        a.protocol = cycle_choice(&PROTOCOL_CHOICES, &a.protocol, true);
                    }
                    return;
                }
                AddField::Official => {
                    if c == ' ' {
                        a.official = !a.official;
                    }
                    return;
                }
                _ => {}
            }
        } else if let Some(config) = self.config_edit.as_mut() {
            match config.field {
                ConfigField::Secrets => {
                    if c == ' ' {
                        config.secrets = cycle_choice(&SECRETS_CHOICES, &config.secrets, true);
                    }
                    return;
                }
                ConfigField::Api => {
                    if c == ' ' {
                        config.api = cycle_choice(&API_CHOICES, &config.api, true);
                    }
                    return;
                }
                ConfigField::RequireClientToken => {
                    if c == ' ' {
                        config.require_client_token = !config.require_client_token;
                    }
                    return;
                }
                _ => {}
            }
        } else if let Some(mm) = self.model_map.as_mut() {
            if let Some(ed) = mm.editing.as_ref() {
                if ed.field == ModelMapField::Provider {
                    return;
                }
            }
        }

        let mut cur = self.text_cursor;
        if let Some((s, digits_only)) = self.focused_text_mut() {
            if !digits_only || c.is_ascii_digit() {
                insert_char_at(s, &mut cur, c);
            }
        }
        self.text_cursor = cur;
    }

    /// Left/Right on a choice field (or a model field with probed candidates)
    /// steps through its options (no-op on plain text fields). Space does the
    /// same going forward on choice fields.
    pub fn edit_cycle(&mut self, forward: bool) {
        if let Some(e) = self.edit.as_mut() {
            match e.field {
                EditField::Model => {
                    if let Some(next) =
                        cycle_model_candidate(&e.available_models, &e.model, forward)
                    {
                        e.model = next;
                    }
                }
                EditField::Protocol => {
                    e.protocol = cycle_choice(&PROTOCOL_CHOICES[1..], &e.protocol, forward);
                }
                _ => {}
            }
        } else if let Some(a) = self.add.as_mut() {
            match a.field {
                AddField::Model => {
                    if let Some(next) =
                        cycle_model_candidate(&a.available_models, &a.model, forward)
                    {
                        a.model = next;
                    }
                }
                AddField::Protocol => {
                    a.protocol = cycle_choice(&PROTOCOL_CHOICES, &a.protocol, forward)
                }
                AddField::Official => a.official = !a.official,
                _ => {}
            }
        } else if let Some(config) = self.config_edit.as_mut() {
            match config.field {
                ConfigField::Secrets => {
                    config.secrets = cycle_choice(&SECRETS_CHOICES, &config.secrets, forward)
                }
                ConfigField::Api => config.api = cycle_choice(&API_CHOICES, &config.api, forward),
                ConfigField::RequireClientToken => {
                    config.require_client_token = !config.require_client_token
                }
                _ => {}
            }
        } else if let Some(mm) = self.model_map.as_mut() {
            let choices = mm.provider_choices.clone();
            if let Some(ed) = mm.editing.as_mut() {
                match ed.field {
                    ModelMapField::Provider if !choices.is_empty() => {
                        let n = choices.len();
                        let next = match choices.iter().position(|p| p == &ed.provider_id) {
                            Some(i) if forward => (i + 1) % n,
                            Some(i) => (i + n - 1) % n,
                            None if forward => 0,
                            None => n - 1,
                        };
                        ed.provider_id = choices[next].clone();
                        let pid = ed.provider_id.clone();
                        // Refresh candidate models for the newly selected provider.
                        ed.available_models =
                            Self::models_for_provider_choice(&self.model_probes, &pid);
                    }
                    ModelMapField::UpstreamModel => {
                        if let Some(next) =
                            cycle_model_candidate(&ed.available_models, &ed.upstream_model, forward)
                        {
                            ed.upstream_model = next;
                        }
                    }
                    _ => {}
                }
            }
        } else if let Some(r) = self.routes_edit.as_mut() {
            if r.editing_model {
                if let Some(entry) = r.entries.get_mut(r.selected_row) {
                    if let Some(next) =
                        cycle_model_candidate(&entry.available_models, &entry.model, forward)
                    {
                        entry.model = next;
                    }
                }
            }
        }
        // Cycling replaced the focused value; keep the caret at the new end so
        // the next keystroke appends instead of inserting at a stale position.
        self.reset_cursor_to_end();
    }

    pub fn edit_backspace(&mut self) {
        if let Some(e) = self.edit.as_mut() {
            if e.field == EditField::Protocol {
                e.protocol = "chat".to_string();
                return;
            }
        } else if let Some(a) = self.add.as_mut() {
            match a.field {
                AddField::Protocol => {
                    a.protocol.clear();
                    return;
                }
                AddField::Official => return,
                _ => {}
            }
        } else if let Some(config) = self.config_edit.as_mut() {
            match config.field {
                ConfigField::Secrets => return,
                ConfigField::Api => {
                    config.api = DEFAULT_API.to_string();
                    return;
                }
                ConfigField::RequireClientToken => {
                    config.require_client_token = false;
                    return;
                }
                _ => {}
            }
        } else if let Some(mm) = self.model_map.as_mut() {
            if let Some(ed) = mm.editing.as_ref() {
                if ed.field == ModelMapField::Provider {
                    return;
                }
            }
        }

        let mut cur = self.text_cursor;
        if let Some((s, _)) = self.focused_text_mut() {
            remove_char_before(s, &mut cur);
        }
        self.text_cursor = cur;
    }

    pub fn edit_next_field(&mut self) {
        if let Some(e) = self.edit.as_mut() {
            e.field = match e.field {
                EditField::BaseUrl => EditField::Model,
                EditField::Model => EditField::Protocol,
                EditField::Protocol => EditField::ApiKey,
                EditField::ApiKey => EditField::BaseUrl,
            };
        } else if let Some(a) = self.add.as_mut() {
            a.field = match a.field {
                AddField::Id => AddField::BaseUrl,
                AddField::BaseUrl => AddField::Model,
                AddField::Model => AddField::ApiKey,
                AddField::ApiKey => AddField::Protocol,
                AddField::Protocol => AddField::Official,
                AddField::Official => AddField::Id,
            };
        } else if let Some(config) = self.config_edit.as_mut() {
            config.field = match config.field {
                ConfigField::Secrets => ConfigField::BaseUrl,
                ConfigField::BaseUrl => ConfigField::Model,
                ConfigField::Model => ConfigField::Api,
                ConfigField::Api => ConfigField::TtftTimeout,
                ConfigField::TtftTimeout => ConfigField::IdleTimeout,
                ConfigField::IdleTimeout => ConfigField::RequireClientToken,
                ConfigField::RequireClientToken => ConfigField::ApiKey,
                ConfigField::ApiKey => ConfigField::Secrets,
            };
        } else if let Some(mm) = self.model_map.as_mut() {
            if let Some(ed) = mm.editing.as_mut() {
                ed.field = match ed.field {
                    ModelMapField::Alias => ModelMapField::Provider,
                    ModelMapField::Provider => ModelMapField::UpstreamModel,
                    ModelMapField::UpstreamModel => ModelMapField::Alias,
                };
            }
        }
        self.reset_cursor_to_end();
    }

    pub fn edit_prev_field(&mut self) {
        if let Some(e) = self.edit.as_mut() {
            e.field = match e.field {
                EditField::BaseUrl => EditField::ApiKey,
                EditField::Model => EditField::BaseUrl,
                EditField::Protocol => EditField::Model,
                EditField::ApiKey => EditField::Protocol,
            };
        } else if let Some(a) = self.add.as_mut() {
            a.field = match a.field {
                AddField::Id => AddField::Official,
                AddField::BaseUrl => AddField::Id,
                AddField::Model => AddField::BaseUrl,
                AddField::ApiKey => AddField::Model,
                AddField::Protocol => AddField::ApiKey,
                AddField::Official => AddField::Protocol,
            };
        } else if let Some(config) = self.config_edit.as_mut() {
            config.field = match config.field {
                ConfigField::Secrets => ConfigField::ApiKey,
                ConfigField::BaseUrl => ConfigField::Secrets,
                ConfigField::Model => ConfigField::BaseUrl,
                ConfigField::Api => ConfigField::Model,
                ConfigField::TtftTimeout => ConfigField::Api,
                ConfigField::IdleTimeout => ConfigField::TtftTimeout,
                ConfigField::RequireClientToken => ConfigField::IdleTimeout,
                ConfigField::ApiKey => ConfigField::RequireClientToken,
            };
        } else if let Some(mm) = self.model_map.as_mut() {
            if let Some(ed) = mm.editing.as_mut() {
                ed.field = match ed.field {
                    ModelMapField::Alias => ModelMapField::UpstreamModel,
                    ModelMapField::Provider => ModelMapField::Alias,
                    ModelMapField::UpstreamModel => ModelMapField::Provider,
                };
            }
        }
        self.reset_cursor_to_end();
    }

    pub fn cancel_edit(&mut self) {
        if self.explain_overlay.is_some() {
            self.explain_overlay = None;
            return;
        }
        if let Some(mm) = self.model_map.as_mut() {
            if mm.explain_bar.focused {
                mm.explain_bar.focused = false;
                return;
            }
            if mm.editing.is_some() {
                mm.editing = None;
                return;
            }
        }
        if let Some(r) = self.routes_edit.as_mut() {
            if r.explain_bar.focused {
                r.explain_bar.focused = false;
                return;
            }
            if r.editing_model {
                r.editing_model = false;
                return;
            }
        }
        self.model_picker = None;
        self.model_list = None;
        self.edit = None;
        self.add = None;
        self.config_edit = None;
        self.model_map = None;
        self.routes_edit = None;
    }

    pub fn submit_input(&mut self, core: &Core) {
        if self.edit.is_some() {
            self.submit_edit(core);
        } else if self.add.is_some() {
            self.submit_add(core);
        } else if self.config_edit.is_some() {
            self.submit_config(core);
        } else if self.model_map.is_some() {
            self.submit_model_map(core);
        } else if self.routes_edit.is_some() {
            self.submit_routes(core);
        }
    }

    fn submit_routes(&mut self, core: &Core) {
        let Some(r) = self.routes_edit.take() else {
            return;
        };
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
        let res = if enabled.is_empty() {
            core.db()
                .clear_routes()
                .map(|()| "Cleared proxy routes".to_string())
        } else {
            core.db()
                .set_routes_with_models(
                    &enabled,
                    r.model_override.as_deref(),
                    &r.target_protocol,
                    &route_models,
                )
                .map(|()| {
                    format!(
                        "Saved {} routes ({} with fixed models)",
                        enabled.len(),
                        route_models.len()
                    )
                })
        };
        match res {
            Ok(msg) => self.message = Some(msg),
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
                self.routes_edit = Some(r);
            }
        }
    }

    fn submit_model_map(&mut self, core: &Core) {
        let Some(ed) = self.model_map.as_mut().and_then(|mm| mm.editing.take()) else {
            return;
        };
        let alias = ed.alias.trim().to_string();
        let provider = ed.provider_id.trim().to_string();
        let upstream = ed.upstream_model.trim().to_string();
        if alias.is_empty() || provider.is_empty() {
            self.message = Some("Error: alias and provider are required".into());
            if let Some(mm) = self.model_map.as_mut() {
                mm.editing = Some(ed);
            }
            return;
        }
        // Pressing Enter on Alias with empty upstream auto-opens ModelPicker so
        // every model-selection entry point uses the same fuzzy picker.
        if upstream.is_empty() {
            if let Some(mm) = self.model_map.as_mut() {
                mm.editing = Some(ed);
            }
            let scope = (provider != "*").then(|| provider.clone());
            let title = format!("Pick upstream · {alias} -> {provider}");
            self.open_model_picker_for(
                core,
                ModelPickerTarget::OverrideUpstream {
                    alias,
                    provider_id: provider,
                },
                scope.as_deref(),
                title,
            );
            return;
        }
        match core
            .db()
            .set_model_mappings_batch(&alias, &[(provider.clone(), upstream.clone())])
        {
            Ok(()) => {
                let (rows, models_merge) = Self::load_model_map_rows(core);
                if let Some(mm) = self.model_map.as_mut() {
                    let idx = rows
                        .iter()
                        .position(|(a, p, _)| a == &alias && p == &provider)
                        .unwrap_or(0);
                    mm.selected_row = idx;
                    mm.rules_cursor = RulesCursor::Override(idx);
                    mm.rows = rows;
                    mm.models_merge = models_merge;
                }
                self.model_map_refresh_matrix(core);
                self.refresh_explain_bar(core);
                self.message = Some(format!("Saved override: {alias} -> {provider}={upstream}"));
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
                if let Some(mm) = self.model_map.as_mut() {
                    mm.editing = Some(ed);
                }
            }
        }
    }

    fn submit_add(&mut self, core: &Core) {
        let Some(add) = self.add.take() else {
            return;
        };
        let protocol = if add.protocol.trim().is_empty() {
            None
        } else {
            match add.protocol.trim().parse::<ProviderProtocol>() {
                Ok(protocol) => Some(protocol),
                Err(error) => {
                    self.message = Some(format!("Error: {error}"));
                    self.add = Some(add);
                    return;
                }
            }
        };
        let requested_url = Some(add.base_url.as_str()).filter(|u| !u.trim().is_empty());
        // An empty URL with no global default would silently create an
        // official-login provider; require that to be an explicit choice.
        if !add.official && core.effective_base_url(requested_url, false).is_none() {
            self.message = Some("Error: Base URL required (or tick Official)".into());
            self.add = Some(add);
            return;
        }
        let mut extra_map = serde_json::Map::new();
        if !add.model.trim().is_empty() {
            extra_map.insert("model".into(), serde_json::json!(add.model.trim()));
        }
        if self.tool.supports_model_list() && !add.model_list.is_empty() {
            extra_map.insert("model_list".into(), serde_json::json!(add.model_list));
        }
        let extra = if extra_map.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::Object(extra_map)
        };
        let input = AddProviderInput {
            id: add.id.trim().to_string(),
            tool: self.tool,
            base_url: requested_url.map(|u| u.trim().to_string()),
            api_key: Some(add.api_key.trim().to_string()).filter(|k| !k.is_empty()),
            protocol,
            extra,
            official: add.official,
            overwrite: false,
        };
        match core.add_provider_from_input(input) {
            Ok(provider) => {
                self.message = Some(format!("Added {}", provider.id));
                self.reload(core);
                if let Some(pos) = self.providers.iter().position(|p| p.id == provider.id) {
                    self.selected = pos;
                }
            }
            Err(error) => {
                // Keep the form (and what was typed) so the user can fix it.
                self.message = Some(format!("Error: {error}"));
                self.add = Some(add);
            }
        }
    }

    fn submit_config(&mut self, core: &Core) {
        let Some(config) = self.config_edit.take() else {
            return;
        };
        let requested_backend = match config.secrets.trim().parse::<SecretsBackend>() {
            Ok(backend) => backend,
            Err(error) => {
                self.message = Some(format!("Error: {error}"));
                self.config_edit = Some(config);
                return;
            }
        };
        if requested_backend != config.active_secrets && !config.api_key.trim().is_empty() {
            self.message = Some(
                "Error: backend change pending; save, restart xfade, then set the API key".into(),
            );
            self.config_edit = Some(config);
            return;
        }
        let ttft_secs = match config.ttft_timeout_secs.trim() {
            "" => None,
            s => match s.parse::<u64>() {
                Ok(v) if v >= 1 => Some(v),
                _ => {
                    self.message =
                        Some("Error: TTFT timeout must be >= 1 second (or blank for 90s)".into());
                    self.config_edit = Some(config);
                    return;
                }
            },
        };
        let idle_secs = match config.idle_timeout_secs.trim() {
            "" => None,
            s => match s.parse::<u64>() {
                Ok(v) if v >= 1 => Some(v),
                _ => {
                    self.message =
                        Some("Error: Idle timeout must be >= 1 second (or blank for 60s)".into());
                    self.config_edit = Some(config);
                    return;
                }
            },
        };
        let result = core.update_config(
            Some(config.secrets.trim()),
            Some(config.base_url.trim()),
            Some(config.model.trim()),
            Some(config.api.trim()),
        );
        if let Err(error) = result {
            self.message = Some(format!("Error: {error}"));
            self.config_edit = Some(config);
            return;
        }
        if let Err(error) = core.set_ttft_timeout_secs(ttft_secs) {
            self.message = Some(format!("Error: {error}"));
            self.config_edit = Some(config);
            return;
        }
        if let Err(error) = core.set_idle_timeout_secs(idle_secs) {
            self.message = Some(format!("Error: {error}"));
            self.config_edit = Some(config);
            return;
        }
        if let Err(error) = core.set_require_client_token(config.require_client_token) {
            self.message = Some(format!("Error: {error}"));
            self.config_edit = Some(config);
            return;
        }
        if !config.api_key.trim().is_empty() {
            if let Err(error) = core.set_global_api_key(config.api_key.trim()) {
                self.message = Some(format!("Settings saved, but API key failed: {error}"));
                return;
            }
        }
        self.message = Some(if requested_backend != config.active_secrets {
            "Saved global defaults; secrets backend changes after restart".into()
        } else {
            "Saved global defaults".into()
        });
    }
}
