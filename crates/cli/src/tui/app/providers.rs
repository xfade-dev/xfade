use super::*;

impl App {
    pub fn switch_selected(&mut self, core: &Core) {
        let Some(id) = self.selected_provider().map(|p| p.id.clone()) else {
            return;
        };
        self.message = Some(match core.use_provider(self.tool, &id, false) {
            Ok(()) => {
                self.flash_until = Some(Instant::now() + FLASH_DURATION);
                format!("Switched to {id}")
            }
            Err(e) => format!("Error: {e}"),
        });
        self.reload(core);
    }

    pub fn start_edit(&mut self) {
        let Some(p) = self.selected_provider() else {
            return;
        };
        let available_models = match self.model_probes.get(&p.id) {
            Some(ModelProbeResult::Models(ms)) => ms.clone(),
            _ => Vec::new(),
        };
        self.edit = Some(EditState {
            provider_id: p.id.clone(),
            field: EditField::BaseUrl,
            base_url: p.base_url.clone().unwrap_or_default(),
            model: p.extra["model"].as_str().unwrap_or("").to_string(),
            model_list: if self.tool.supports_model_list() {
                extra_model_list(&p.extra)
            } else {
                Vec::new()
            },
            protocol: p.protocol.to_string(),
            api_key: String::new(),
            available_models,
        });
        self.reset_cursor_to_end();
    }

    pub fn start_add(&mut self, core: &Core) {
        let config = core.config();
        let mut seen = HashSet::new();
        let mut available_models = Vec::new();
        for res in self.model_probes.values() {
            if let ModelProbeResult::Models(ms) = res {
                for m in ms {
                    if seen.insert(m.clone()) {
                        available_models.push(m.clone());
                    }
                }
            }
        }
        self.add = Some(AddState {
            field: AddField::Id,
            id: String::new(),
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            protocol: String::new(),
            official: false,
            global_base_url: config.base_url.filter(|u| !u.trim().is_empty()),
            global_model: config.model.filter(|m| !m.trim().is_empty()),
            model_list: Vec::new(),
            available_models,
        });
        self.message = None;
        self.reset_cursor_to_end();
    }

    #[cfg(test)]
    pub fn start_config(&mut self, core: &Core) {
        self.start_config_with_probe(core, true);
    }

    pub fn start_config_deferred(&mut self, core: &Core) {
        self.start_config_with_probe(core, false);
    }

    fn start_config_with_probe(&mut self, core: &Core, probe_now: bool) {
        let config = core.config();
        let (api_key_is_set, api_key_checking) = if probe_now {
            (core.global_api_key().is_some(), false)
        } else {
            (false, true)
        };
        self.config_edit = Some(ConfigState {
            field: ConfigField::Secrets,
            active_secrets: core.active_secrets_backend().unwrap_or(config.secrets),
            secrets: config.secrets.to_string(),
            base_url: config.base_url.unwrap_or_default(),
            model: config.model.unwrap_or_default(),
            api: config.api.unwrap_or_else(|| DEFAULT_API.to_string()),
            ttft_timeout_secs: config
                .ttft_timeout_secs
                .map(|s| s.to_string())
                .unwrap_or_default(),
            idle_timeout_secs: config
                .idle_timeout_secs
                .map(|s| s.to_string())
                .unwrap_or_default(),
            require_client_token: config.require_client_token,
            api_key: String::new(),
            api_key_is_set,
            api_key_checking,
        });
        self.message = None;
        self.reset_cursor_to_end();
    }

    pub fn apply_global_key_status(&mut self, is_set: bool) {
        if let Some(cfg) = self.config_edit.as_mut() {
            cfg.api_key_is_set = is_set;
            cfg.api_key_checking = false;
        }
    }

    pub(super) fn models_for_provider_choice(
        model_probes: &HashMap<String, ModelProbeResult>,
        provider_id: &str,
    ) -> Vec<String> {
        if provider_id != "*" {
            if let Some(ModelProbeResult::Models(ms)) = model_probes.get(provider_id) {
                return ms.clone();
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for res in model_probes.values() {
            if let ModelProbeResult::Models(ms) = res {
                for m in ms {
                    if seen.insert(m.clone()) {
                        out.push(m.clone());
                    }
                }
            }
        }
        out.sort();
        out
    }

    pub fn request_delete(&mut self) {
        let Some((id, is_active)) = self
            .selected_provider()
            .map(|provider| (provider.id.clone(), provider.is_active))
        else {
            return;
        };
        if is_active {
            self.message = Some("Error: the active provider cannot be removed".into());
            return;
        }
        self.delete_confirm = Some(id.clone());
        self.message = Some(format!("Remove {id}? [y/N]"));
    }

    pub fn confirm_delete(&mut self, core: &Core, confirmed: bool) {
        let Some(id) = self.delete_confirm.take() else {
            return;
        };
        if confirmed {
            self.message = Some(match core.remove(self.tool, &id) {
                Ok(()) => {
                    // Drop stale probe state so a re-added id doesn't show an
                    // old latency badge.
                    self.probes.remove(&id);
                    self.probing.remove(&id);
                    self.model_probes.remove(&id);
                    self.model_probing.remove(&id);
                    format!("Removed {id}")
                }
                Err(error) => format!("Error: {error}"),
            });
            self.reload(core);
        } else {
            self.message = Some("Removal cancelled".into());
        }
    }

    pub fn submit_edit(&mut self, core: &Core) {
        let Some(e) = self.edit.take() else {
            return;
        };
        // Mutate the existing provider (not a fresh Provider::new) so keys like
        // `_original_model` / `remove_provider` in `extra` survive the edit.
        let Some(mut provider) = self
            .providers
            .iter()
            .find(|p| p.id == e.provider_id)
            .cloned()
        else {
            self.message = Some(format!("Error: {} not found", e.provider_id));
            return;
        };
        provider.base_url = match e.base_url.trim() {
            "" => None,
            s => Some(s.to_string()),
        };
        let mut map = provider.extra.as_object().cloned().unwrap_or_default();
        match e.model.trim() {
            "" => {
                map.remove("model");
            }
            m => {
                map.insert("model".into(), serde_json::Value::String(m.to_string()));
            }
        }
        // An empty list means "only the default model"; drop the key so the
        // stored provider looks exactly like a pre-multi-model one. Single-model
        // tools also drop any stale key left by older versions.
        if !self.tool.supports_model_list() || e.model_list.is_empty() {
            map.remove("model_list");
        } else {
            map.insert(
                "model_list".into(),
                serde_json::Value::Array(
                    e.model_list
                        .iter()
                        .map(|m| serde_json::Value::String(m.clone()))
                        .collect(),
                ),
            );
        }
        // Un-ticking a model in the overlay must also drop it from a
        // tool-native `extra.models` shape, or the adapters would go on
        // registering it. What counts as registered is decided by `model` and
        // `model_list` alone, so `models` itself is left out of that check.
        if self.tool.supports_model_list() {
            let mut declared = map.clone();
            declared.remove("models");
            let registered = xfade_core::adapters::model_ids(&serde_json::Value::Object(declared));
            prune_native_models(&mut map, &registered);
        }
        provider.extra = serde_json::Value::Object(map);
        if let Ok(proto) = e.protocol.trim().parse::<ProviderProtocol>() {
            provider.protocol = proto;
        }
        // Blank api key = keep the stored secret (pass None to update_provider).
        let api_key = match e.api_key.trim() {
            "" => None,
            s => Some(s.to_string()),
        };
        let was_active = provider.is_active;
        self.message = Some(match core.update_provider(&provider, api_key.as_deref()) {
            Ok(()) => format!("Saved {}", e.provider_id),
            Err(err) => format!("Error: {err}"),
        });
        // If the edited provider is the active route, re-apply the adapter so
        // the tool's live config tracks the change immediately.
        if was_active {
            let direct = core.is_direct(self.tool).unwrap_or(false);
            if let Err(err) = core.use_provider(self.tool, &e.provider_id, direct) {
                self.message = Some(format!("Saved, but re-apply failed: {err}"));
            }
        }
        self.last_trust_refresh = Instant::now() - std::time::Duration::from_secs(10);
        self.reload(core);
    }

    pub fn import_current(&mut self, core: &Core) {
        match core.import(self.tool) {
            Ok(Some(p)) => {
                self.message = Some(format!(
                    "Imported {} config as '{}'",
                    self.tool.as_str(),
                    p.id
                ));
                self.reload(core);
                if let Some(idx) = self.providers.iter().position(|item| item.id == p.id) {
                    self.selected = idx;
                }
            }
            Ok(None) => {
                self.message = Some(format!(
                    "No existing config found for {}",
                    self.tool.as_str()
                ));
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn request_direct_switch(&mut self) {
        let Some(p) = self.selected_provider() else {
            return;
        };
        if p.is_official() {
            self.message = Some("Official provider does not use --direct mode".into());
            return;
        }
        let id = p.id.clone();
        self.direct_confirm = Some(id.clone());
        self.message = Some(format!(
            "Switch to {id} in DIRECT mode (writes raw key to disk)? [y/N]"
        ));
    }

    pub fn confirm_direct_switch(&mut self, core: &Core, confirmed: bool) {
        let Some(id) = self.direct_confirm.take() else {
            return;
        };
        if confirmed {
            self.message = Some(match core.use_provider(self.tool, &id, true) {
                Ok(()) => {
                    self.flash_until = Some(Instant::now() + FLASH_DURATION);
                    format!("Switched to {id} (direct)")
                }
                Err(e) => format!("Error: {e}"),
            });
            self.last_trust_refresh = Instant::now() - std::time::Duration::from_secs(10);
            self.reload(core);
        } else {
            self.message = Some("Direct switch cancelled".into());
        }
    }

    pub fn open_backups(&mut self, core: &Core) {
        match core.backups(self.tool) {
            Ok(items) if items.is_empty() => {
                self.message = Some(format!("No backups found for {}", self.tool.as_str()));
            }
            Ok(items) => {
                self.backups_picker = Some(BackupPickerState {
                    items,
                    selected: 0,
                    confirm_restore: false,
                });
                self.message = None;
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn backups_next(&mut self) {
        if let Some(bp) = self.backups_picker.as_mut() {
            if !bp.items.is_empty() && !bp.confirm_restore {
                bp.selected = (bp.selected + 1) % bp.items.len();
            }
        }
    }

    pub fn backups_prev(&mut self) {
        if let Some(bp) = self.backups_picker.as_mut() {
            if !bp.items.is_empty() && !bp.confirm_restore {
                bp.selected = (bp.selected + bp.items.len() - 1) % bp.items.len();
            }
        }
    }

    pub fn request_restore_backup(&mut self) {
        let Some(bp) = self.backups_picker.as_mut() else {
            return;
        };
        let Some(path) = bp.items.get(bp.selected) else {
            return;
        };
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("backup");
        bp.confirm_restore = true;
        self.message = Some(format!("Restore {name}? [y/N]"));
    }

    pub fn confirm_restore_backup(&mut self, core: &Core, confirmed: bool) {
        let Some(mut bp) = self.backups_picker.take() else {
            return;
        };
        if !confirmed {
            bp.confirm_restore = false;
            self.backups_picker = Some(bp);
            self.message = Some("Restore cancelled".into());
            return;
        }
        let Some(path) = bp.items.get(bp.selected) else {
            return;
        };
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("backup")
            .to_string();
        match core.restore_backup(self.tool, path) {
            Ok(()) => {
                self.message = Some(format!("Restored backup {name}"));
                self.last_trust_refresh = Instant::now() - std::time::Duration::from_secs(10);
                self.reload(core);
            }
            Err(e) => {
                self.message = Some(format!("Error: {e}"));
            }
        }
    }

    pub fn close_backups(&mut self) {
        self.backups_picker = None;
        self.message = None;
    }
}

/// Keep only the entries of a tool-native `extra.models` shape whose id is
/// still registered: an array of `{id}` / strings (Pi/OMP) or an `{id: {...}}`
/// map (OpenCode). An emptied `models` is removed altogether.
fn prune_native_models(
    map: &mut serde_json::Map<String, serde_json::Value>,
    registered: &[String],
) {
    let keeps = |id: &str| {
        let id = id.trim();
        registered.iter().any(|r| r == id)
    };
    match map.get_mut("models") {
        Some(serde_json::Value::Array(items)) => {
            items.retain(|item| {
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .or_else(|| item.as_str());
                id.is_some_and(keeps)
            });
        }
        Some(serde_json::Value::Object(entries)) => entries.retain(|id, _| keeps(id)),
        _ => {}
    }
    let emptied = match map.get("models") {
        Some(serde_json::Value::Array(items)) => items.is_empty(),
        Some(serde_json::Value::Object(entries)) => entries.is_empty(),
        _ => false,
    };
    if emptied {
        map.remove("models");
    }
}
