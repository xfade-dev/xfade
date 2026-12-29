use super::{
    atomic_write, capture_default_provider, client_base_url, load_json_or_empty, model_ids,
    save_json_pretty, ToolAdapter,
};
use crate::error::{CoreError, Result};
use crate::models::{Provider, ToolKind};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Oh My Pi (OMP) adapter.
///
/// OMP stores its config at `~/.omp/agent/`:
/// - `settings.json` — `defaultProvider`, `defaultModel`, `roles`
/// - `models.yml` — custom providers in YAML format
/// - `auth.json` — credential store (not modified by xfade)
///
/// Strategy:
/// 1. Modify `settings.json` to point `defaultProvider` to `xfade`.
/// 2. Add/replace the `xfade` provider entry in `models.yml`.
///
/// When switching back to official: restore the original `defaultProvider`
/// and remove the xfade entry from `models.yml`.
pub struct OmpAdapter {
    home: PathBuf,
}

impl OmpAdapter {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    fn agent_dir(&self) -> PathBuf {
        self.home.join(".omp").join("agent")
    }

    fn settings_path(&self) -> PathBuf {
        self.agent_dir().join("settings.json")
    }

    fn models_path(&self) -> PathBuf {
        self.agent_dir().join("models.yml")
    }

    fn config_path(&self) -> PathBuf {
        self.agent_dir().join("config.yml")
    }

    fn load_yaml_file(&self, path: &Path) -> Result<Option<Value>> {
        let text = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let yaml_val: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| CoreError::ConfigParse {
                path: path.display().to_string(),
                msg: format!("YAML parse error: {e}"),
            })?;
        let v: Value = serde_json::to_value(&yaml_val).map_err(|e| CoreError::ConfigParse {
            path: path.display().to_string(),
            msg: e.to_string(),
        })?;
        if !v.is_object() {
            return Err(CoreError::ConfigParse {
                path: path.display().to_string(),
                msg: format!(
                    "{} top-level must be an object",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("YAML")
                ),
            });
        }
        Ok(Some(v))
    }

    /// Parse a minimal YAML `models.yml` and return a JSON Value representation.
    /// Only handles the `providers` top-level key with basic scalar fields
    /// (baseUrl, api, apiKey, models array).
    fn load_models_yml(&self) -> Result<Value> {
        Ok(self
            .load_yaml_file(&self.models_path())?
            .unwrap_or_else(|| json!({"providers": {}})))
    }

    fn save_yaml_file(&self, path: &Path, doc: &Value) -> Result<()> {
        let yaml_str = serde_yaml::to_string(doc).map_err(|e| CoreError::ConfigParse {
            path: path.display().to_string(),
            msg: format!("YAML serialize error: {e}"),
        })?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        atomic_write(path, yaml_str.as_bytes())
    }

    fn save_models_yml(&self, doc: &Value) -> Result<()> {
        self.save_yaml_file(&self.models_path(), doc)
    }

    fn sync_config_yml(
        &self,
        target_model_ref: Option<&str>,
        restore_default: Option<&str>,
    ) -> Result<()> {
        let config_path = self.config_path();
        let Some(mut doc) = self.load_yaml_file(&config_path)? else {
            return Ok(());
        };
        let obj = doc.as_object_mut().unwrap();
        let mut changed = false;

        if let Some(target_ref) = target_model_ref {
            let roles = obj
                .entry("modelRoles".to_string())
                .or_insert_with(|| json!({}));
            if let Some(roles_obj) = roles.as_object_mut() {
                if roles_obj.get("default").and_then(|v| v.as_str()) != Some(target_ref) {
                    roles_obj.insert("default".to_string(), json!(target_ref));
                    changed = true;
                }
                for (role, val) in roles_obj.iter_mut() {
                    if role != "default"
                        && val
                            .as_str()
                            .is_some_and(|s| s.starts_with("xfade/") && s != target_ref)
                    {
                        *val = json!(target_ref);
                        changed = true;
                    }
                }
            }
        } else if let Some(roles_obj) = obj.get_mut("modelRoles").and_then(|v| v.as_object_mut()) {
            if let Some(orig) = restore_default {
                if roles_obj.get("default").and_then(|v| v.as_str()) != Some(orig) {
                    roles_obj.insert("default".to_string(), json!(orig));
                    changed = true;
                }
            } else if roles_obj
                .get("default")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.starts_with("xfade/"))
            {
                roles_obj.remove("default");
                changed = true;
            }
            let xfade_roles: Vec<String> = roles_obj
                .iter()
                .filter(|(k, v)| {
                    *k != "default" && v.as_str().is_some_and(|s| s.starts_with("xfade/"))
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in xfade_roles {
                roles_obj.remove(&k);
                changed = true;
            }
        }

        if changed {
            self.save_yaml_file(&config_path, &doc)?;
        }
        Ok(())
    }
}

impl ToolAdapter for OmpAdapter {
    fn tool(&self) -> ToolKind {
        ToolKind::OhMyPi
    }

    fn config_paths(&self) -> Vec<PathBuf> {
        vec![self.settings_path(), self.models_path(), self.config_path()]
    }

    fn apply(&self, provider: &Provider, api_key: Option<&str>) -> Result<()> {
        let mut settings = load_json_or_empty(&self.settings_path())?;
        let mut models = self.load_models_yml()?;

        let settings_obj = settings.as_object_mut().unwrap();

        if provider.is_official() {
            // Restore original defaultProvider if saved.
            if let Some(original) = provider
                .extra
                .get("_original_default_provider")
                .and_then(|v| v.as_str())
            {
                settings_obj.insert("defaultProvider".to_string(), json!(original));
            }
            // Remove xfade provider from models.yml.
            let providers = models
                .as_object_mut()
                .and_then(|m| m.get_mut("providers"))
                .and_then(|v| v.as_object_mut());
            if let Some(providers) = providers {
                providers.remove("xfade");
            }
            let restore_role = provider
                .extra
                .get("_original_model_role_default")
                .and_then(|v| v.as_str());
            self.sync_config_yml(None, restore_role)?;
        } else {
            // The original defaultProvider for the first switch to third-party is written
            // into provider.extra by service::patch_original_capture before apply; here we
            // only write the target value.
            settings_obj.insert("defaultProvider".to_string(), json!("xfade"));

            // Add/update xfade provider in models.yml.
            let models_obj = models.as_object_mut().unwrap();
            let providers = models_obj.entry("providers").or_insert_with(|| json!({}));
            let providers = providers
                .as_object_mut()
                .ok_or_else(|| CoreError::ConfigParse {
                    path: self.models_path().display().to_string(),
                    msg: "models.yml 'providers' must be an object".into(),
                })?;
            let base_url = provider
                .base_url
                .as_deref()
                .unwrap_or("http://127.0.0.1:24860");
            let existing = providers.get("xfade").and_then(|v| v.as_object());
            let existing_api = existing.and_then(|o| o.get("api")).and_then(|v| v.as_str());
            let existing_models = existing
                .and_then(|o| o.get("models"))
                .and_then(|v| v.as_array())
                .filter(|a| !a.is_empty())
                .cloned();

            let api_type = super::resolve_pi_style_api(provider, base_url, existing_api);
            let base_url = client_base_url(base_url, &api_type);

            // Every configured model is registered so OMP's own picker can
            // switch between them; `extra.model` leads as the default. Existing
            // non-limit fields are preserved while `extra.models` (including
            // catalog-discovered limits) overlays matching keys. Never inject a
            // hardcoded 128k fallback — OMP treats `contextWindow` as optional.
            let native = provider.extra.get("models").and_then(|v| v.as_array());
            let extra_cw = super::positive_extra_u32(&provider.extra, "context_window");
            let extra_max_tokens = super::positive_extra_u32(&provider.extra, "max_tokens");
            let mut ids = model_ids(&provider.extra);
            if ids.is_empty() {
                ids = model_ids(&json!({ "models": existing_models }));
                if ids.is_empty() {
                    ids.push("gpt-4o".to_string());
                }
            }
            let models_val = Value::Array(super::merge_pi_style_model_entries(
                &ids,
                native,
                existing_models.as_ref(),
                extra_cw,
                extra_max_tokens,
                true,
            ));

            let mut entry = existing.cloned().unwrap_or_default();
            entry.insert("baseUrl".to_string(), json!(base_url));
            entry.insert("api".to_string(), json!(api_type));
            entry.insert(
                "apiKey".to_string(),
                json!(api_key.unwrap_or("placeholder")),
            );
            let effective_model_id = models_val
                .as_array()
                .and_then(|a| a.first())
                .and_then(|m| m.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("gpt-4o")
                .to_string();
            entry.insert("models".to_string(), models_val);
            match provider
                .extra
                .get("compat")
                .and_then(|v| v.as_object())
                .filter(|m| !m.is_empty())
            {
                Some(compat) => {
                    entry.insert("compat".to_string(), Value::Object(compat.clone()));
                }
                None => {
                    entry.remove("compat");
                }
            }
            providers.insert("xfade".to_string(), Value::Object(entry));
            let target_role = format!("xfade/{effective_model_id}");
            self.sync_config_yml(Some(&target_role), None)?;
        }

        self.save_models_yml(&models)?;
        save_json_pretty(&self.settings_path(), &settings)
    }

    fn read_current(&self) -> Result<Option<(Provider, Option<String>)>> {
        let models = self.load_models_yml()?;
        let providers = models.get("providers").and_then(|v| v.as_object());
        let Some(providers) = providers else {
            return Ok(None);
        };
        for (id, prov) in providers {
            if id != "xfade" {
                continue;
            }
            let base_url = prov
                .get("baseUrl")
                .and_then(|v| v.as_str())
                .map(String::from);
            let api_key = prov
                .get("apiKey")
                .and_then(|v| v.as_str())
                .map(String::from);
            let api = prov
                .get("api")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut p = Provider::new("xfade", ToolKind::OhMyPi, base_url);
            if let Some(api_str) = api {
                p.protocol = super::protocol_from_pi_style_api(api_str);
            }
            let mut extra = serde_json::Map::new();
            if let Some(api_str) = api {
                extra.insert("api".to_string(), json!(api_str));
            }
            if let Some(compat) = prov
                .get("compat")
                .and_then(|v| v.as_object())
                .filter(|m| !m.is_empty())
            {
                extra.insert("compat".to_string(), Value::Object(compat.clone()));
            }
            if let Some(models_list) = prov.get("models") {
                if let Some(first_id) = models_list
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|m| m.get("id"))
                    .and_then(|v| v.as_str())
                {
                    extra.insert("model".to_string(), json!(first_id));
                }
                extra.insert("models".to_string(), models_list.clone());
            }
            if !extra.is_empty() {
                p.extra = Value::Object(extra);
            }
            return Ok(Some((p, api_key)));
        }
        Ok(None)
    }

    /// Read the current `defaultProvider` from settings.json (and `modelRoles.default`
    /// from `config.yml` when present) as the restore target when switching back to official.
    fn capture_original_state(&self) -> Result<Option<serde_json::Value>> {
        let mut map = serde_json::Map::new();
        if let Some(Value::Object(dp_map)) = capture_default_provider(&self.settings_path())? {
            map.extend(dp_map);
        }
        if let Some(cfg) = self.load_yaml_file(&self.config_path())? {
            if let Some(role_default) = cfg
                .get("modelRoles")
                .and_then(|r| r.get("default"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty() && !s.starts_with("xfade/"))
            {
                map.insert(
                    "_original_model_role_default".to_string(),
                    json!(role_default),
                );
            }
        }
        if map.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Value::Object(map)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, OmpAdapter) {
        let dir = tempfile::tempdir().unwrap();
        let ad = OmpAdapter::new(dir.path());
        (dir, ad)
    }

    fn write_initial(dir: &tempfile::TempDir) {
        std::fs::create_dir_all(dir.path().join(".omp/agent")).unwrap();
        std::fs::write(
            dir.path().join(".omp/agent/settings.json"),
            json!({"defaultProvider": "anthropic", "defaultModel": "claude-sonnet-4"}).to_string(),
        )
        .unwrap();
    }

    #[test]
    fn apply_third_party_writes_models_and_settings() {
        let (dir, ad) = setup();
        write_initial(&dir);

        let mut p = Provider::new("xfade", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o"});
        ad.apply(&p, Some("sk-test")).unwrap();

        // Verify models.yml was created.
        let models_raw = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        assert!(models_raw.contains("xfade"));
        assert!(models_raw.contains("http://x"));
        assert!(models_raw.contains("openai-completions"));

        // Verify settings.json.
        let settings_raw =
            std::fs::read_to_string(dir.path().join(".omp/agent/settings.json")).unwrap();
        let settings: Value = serde_json::from_str(&settings_raw).unwrap();
        assert_eq!(settings["defaultProvider"], "xfade");
    }

    #[test]
    fn apply_official_restores_default() {
        let (dir, ad) = setup();
        write_initial(&dir);

        // First apply third-party.
        let mut p = Provider::new("xfade", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o", "_original_default_provider": "anthropic"});
        ad.apply(&p, Some("k")).unwrap();

        // Then restore official.
        let mut official = Provider::new("official", ToolKind::OhMyPi, None);
        official.extra = json!({"_original_default_provider": "anthropic"});
        ad.apply(&official, None).unwrap();

        let settings_raw =
            std::fs::read_to_string(dir.path().join(".omp/agent/settings.json")).unwrap();
        let settings: Value = serde_json::from_str(&settings_raw).unwrap();
        assert_eq!(settings["defaultProvider"], "anthropic");
    }

    #[test]
    fn read_current_returns_xfade_entry() {
        let (_dir, ad) = setup();
        let mut p = Provider::new("xfade", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o"});
        ad.apply(&p, Some("sk-9")).unwrap();

        let (got, key) = ad.read_current().unwrap().unwrap();
        assert_eq!(got.base_url.as_deref(), Some("http://x/v1"));
        assert_eq!(key.as_deref(), Some("sk-9"));
    }

    #[test]
    fn read_current_none_when_no_xfade() {
        let (_dir, ad) = setup();
        assert!(ad.read_current().unwrap().is_none());
    }

    #[test]
    fn capture_original_state_reads_default_provider() {
        let (dir, ad) = setup();
        write_initial(&dir);
        let captured = ad.capture_original_state().unwrap().unwrap();
        assert_eq!(
            captured["_original_default_provider"], "anthropic",
            "should read the defaultProvider from settings.json"
        );
    }

    #[test]
    fn capture_original_state_none_when_no_settings() {
        let (_dir, ad) = setup();
        assert!(ad.capture_original_state().unwrap().is_none());
    }

    #[test]
    fn capture_original_state_none_when_no_default_provider_field() {
        let (dir, ad) = setup();
        std::fs::create_dir_all(dir.path().join(".omp/agent")).unwrap();
        std::fs::write(
            dir.path().join(".omp/agent/settings.json"),
            json!({"defaultModel": "x"}).to_string(),
        )
        .unwrap();
        assert!(ad.capture_original_state().unwrap().is_none());
    }

    #[test]
    fn read_current_preserves_api_and_model_for_roundtrip() {
        let (dir, ad) = setup();
        let mut p = Provider::new(
            "xfade",
            ToolKind::OhMyPi,
            Some("http://127.0.0.1:24860/v1".into()),
        );
        p.protocol = crate::models::ProviderProtocol::Responses;
        p.extra = json!({"model": "deepseek-v4-pro", "api": "openai-responses"});
        ad.apply(&p, Some("sk-local")).unwrap();

        let (got, key) = ad.read_current().unwrap().unwrap();
        assert_eq!(key.as_deref(), Some("sk-local"));
        assert_eq!(got.extra["api"], "openai-responses");
        assert_eq!(got.extra["model"], "deepseek-v4-pro");
        assert_eq!(got.protocol, crate::models::ProviderProtocol::Responses);

        ad.apply(&got, key.as_deref()).unwrap();
        let raw = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        assert!(raw.contains("openai-responses"), "{raw}");
        assert!(raw.contains("deepseek-v4-pro"), "{raw}");
    }

    #[test]
    fn apply_derives_api_from_protocol_and_preserves_gateway_manual_edits() {
        let (dir, ad) = setup();
        // 1. protocol=Responses without extra.api -> openai-responses
        let mut p_resp = Provider::new(
            "xfade",
            ToolKind::OhMyPi,
            Some("http://127.0.0.1:24860".into()),
        );
        p_resp.protocol = crate::models::ProviderProtocol::Responses;
        p_resp.extra = json!({"model": "deepseek-v4-pro"});
        ad.apply(&p_resp, Some("k")).unwrap();
        let raw = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        assert!(raw.contains("openai-responses"), "{raw}");

        // 2. Gateway apply without extra.api/extra.model preserves existing models.yml api & models
        let p_plain = Provider::new(
            "devops",
            ToolKind::OhMyPi,
            Some("https://upstream/v1".into()),
        );
        ad.apply_gateway(&p_plain, "tok-new", 24860).unwrap();
        let raw2 = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        assert!(raw2.contains("openai-responses"), "{raw2}");
        assert!(raw2.contains("deepseek-v4-pro"), "{raw2}");
    }

    #[test]
    fn apply_syncs_and_restores_config_yml_model_roles() {
        let (dir, ad) = setup();
        write_initial(&dir);
        let cfg_path = dir.path().join(".omp/agent/config.yml");
        std::fs::write(
            &cfg_path,
            "symbolPreset: unicode\nmodelRoles:\n  default: openai-codex/gpt-5.6-luna\n  smol: xfade/deepseek-v4-flash\n",
        )
        .unwrap();

        let captured = ad.capture_original_state().unwrap().unwrap();
        assert_eq!(
            captured["_original_model_role_default"],
            "openai-codex/gpt-5.6-luna"
        );

        let mut p = Provider::new("xfade", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "deepseek-v4.1-flash"});
        ad.apply(&p, Some("k")).unwrap();

        let cfg_after: Value =
            serde_yaml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg_after["symbolPreset"], "unicode");
        assert_eq!(
            cfg_after["modelRoles"]["default"],
            "xfade/deepseek-v4.1-flash"
        );
        assert_eq!(cfg_after["modelRoles"]["smol"], "xfade/deepseek-v4.1-flash");

        let mut official = Provider::new("official", ToolKind::OhMyPi, None);
        official.extra = captured;
        ad.apply(&official, None).unwrap();

        let cfg_restored: Value =
            serde_yaml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(
            cfg_restored["modelRoles"]["default"],
            "openai-codex/gpt-5.6-luna"
        );
        assert!(cfg_restored["modelRoles"].get("smol").is_none());
    }

    #[test]
    fn apply_omits_hardcoded_128k_preserves_fields_and_writes_limits() {
        let (dir, ad) = setup();
        std::fs::create_dir_all(dir.path().join(".omp/agent")).unwrap();
        std::fs::write(
            dir.path().join(".omp/agent/models.yml"),
            serde_yaml::to_string(&json!({
                "providers": {
                    "xfade": {
                        "baseUrl": "http://127.0.0.1:24860/v1",
                        "api": "openai-completions",
                        "apiKey": "old",
                        "models": [{
                            "id": "claude-sonnet-5-5",
                            "name": "Sonnet",
                            "reasoning": true,
                            "contextWindow": 200000,
                            "maxTokens": 64000
                        }]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut p = Provider::new(
            "office",
            ToolKind::OhMyPi,
            Some("https://gw.example/v1".into()),
        );
        p.extra = json!({
            "model": "claude-sonnet-5-5",
            "model_list": ["fresh-model", "zero-limit"],
            "models": [
                {"id": "claude-sonnet-5-5", "contextWindow": 1000000, "maxTokens": 0},
                {"id": "zero-limit", "contextWindow": 0, "maxTokens": 0}
            ]
        });
        ad.apply(&p, Some("k")).unwrap();

        let raw = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        let doc: Value = serde_yaml::from_str(&raw).unwrap();
        let entries = doc["providers"]["xfade"]["models"].as_array().unwrap();
        let claude = entries
            .iter()
            .find(|m| m["id"] == "claude-sonnet-5-5")
            .unwrap();
        assert_eq!(claude["name"], "Sonnet");
        assert!(claude.get("reasoning").is_none());
        assert_eq!(claude["contextWindow"], 1000000);
        assert!(claude.get("maxTokens").is_none());

        let fresh = entries.iter().find(|m| m["id"] == "fresh-model").unwrap();
        assert_eq!(fresh["name"], "fresh-model");
        assert!(fresh.get("contextWindow").is_none());

        let zero = entries.iter().find(|m| m["id"] == "zero-limit").unwrap();
        assert!(zero.get("contextWindow").is_none());
        assert!(zero.get("maxTokens").is_none());
    }
}
