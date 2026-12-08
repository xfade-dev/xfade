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
            protocol: p.protocol.to_string(),
            api_key: String::new(),
            available_models,
        });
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
            available_models,
        });
        self.message = None;
    }

    pub fn start_config(&mut self, core: &Core) {
        let config = core.config();
        let api_key_is_set = core.global_api_key().is_some();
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
        });
        self.message = None;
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
}
