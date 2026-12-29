use super::{
    capture_default_provider, client_base_url, load_json_or_empty, model_ids, save_json_pretty,
    ToolAdapter,
};
use crate::error::{CoreError, Result};
use crate::models::{Provider, ToolKind};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Pi Coding Agent adapter.
///
/// Pi stores its config at `~/.pi/agent/`:
/// - `settings.json` — `defaultProvider`, `defaultModel`
/// - `models.json` — custom providers (`providers.<id>.baseUrl` + `apiKey`)
/// - `auth.json` — credential store (not modified by xfade)
///
/// When applying a third-party provider:
/// 1. Add/replace a provider entry in `models.json`
/// 2. Set `defaultProvider` in `settings.json` to xfade's local proxy
///
/// When switching back to official: restore `defaultProvider` to the
/// original value (saved on first apply) and remove the xfade entry.
pub struct PiAdapter {
    home: PathBuf,
}

impl PiAdapter {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    fn agent_dir(&self) -> PathBuf {
        self.home.join(".pi").join("agent")
    }

    fn settings_path(&self) -> PathBuf {
        self.agent_dir().join("settings.json")
    }

    fn models_path(&self) -> PathBuf {
        self.agent_dir().join("models.json")
    }
}

impl ToolAdapter for PiAdapter {
    fn tool(&self) -> ToolKind {
        ToolKind::Pi
    }

    fn config_paths(&self) -> Vec<PathBuf> {
        vec![self.settings_path(), self.models_path()]
    }

    fn apply(&self, provider: &Provider, api_key: Option<&str>) -> Result<()> {
        let mut settings = load_json_or_empty(&self.settings_path())?;
        let mut models = load_json_or_empty(&self.models_path())?;

        let settings_obj = settings.as_object_mut().unwrap();
        let models_obj = models.as_object_mut().unwrap();

        if provider.is_official() {
            // Restore original defaultProvider if saved.
            if let Some(original) = provider
                .extra
                .get("_original_default_provider")
                .and_then(|v| v.as_str())
            {
                settings_obj.insert("defaultProvider".to_string(), json!(original));
            }
            // Remove xfade provider entry from models.json.
            if let Some(providers) = models_obj
                .get_mut("providers")
                .and_then(|v| v.as_object_mut())
            {
                providers.remove("xfade");
            }
        } else {
            // The original defaultProvider for the first switch to third-party is written
            // into provider.extra by service::patch_original_capture before apply; here we
            // only write the target value.
            settings_obj.insert("defaultProvider".to_string(), json!("xfade"));

            // Add/update xfade provider in models.json.
            let providers = models_obj.entry("providers").or_insert_with(|| json!({}));
            let providers = providers
                .as_object_mut()
                .ok_or_else(|| CoreError::ConfigParse {
                    path: self.models_path().display().to_string(),
                    msg: "models.json 'providers' must be an object".into(),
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

            // Every configured model is registered so Pi's own picker can
            // switch between them; `extra.model` leads as the default. Existing
            // non-limit fields are preserved while `extra.models` (including
            // catalog-discovered limits) overlays matching keys.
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
            let models_val = serde_json::Value::Array(super::merge_pi_style_model_entries(
                &ids,
                native,
                existing_models.as_ref(),
                extra_cw,
                extra_max_tokens,
                false,
            ));

            let mut entry = existing.cloned().unwrap_or_default();
            entry.insert("baseUrl".to_string(), json!(base_url));
            entry.insert("api".to_string(), json!(api_type));
            entry.insert(
                "apiKey".to_string(),
                json!(api_key.unwrap_or("placeholder")),
            );
            entry.insert("models".to_string(), models_val);
            match provider
                .extra
                .get("compat")
                .and_then(|v| v.as_object())
                .filter(|m| !m.is_empty())
            {
                Some(compat) => {
                    entry.insert(
                        "compat".to_string(),
                        serde_json::Value::Object(compat.clone()),
                    );
                }
                None => {
                    entry.remove("compat");
                }
            }
            providers.insert("xfade".to_string(), serde_json::Value::Object(entry));
        }

        save_json_pretty(&self.models_path(), &models)?;
        save_json_pretty(&self.settings_path(), &settings)
    }

    fn read_current(&self) -> Result<Option<(Provider, Option<String>)>> {
        let models = load_json_or_empty(&self.models_path())?;
        let providers = models.get("providers").and_then(|v| v.as_object());
        let Some(providers) = providers else {
            return Ok(None);
        };
        // Look for the xfade provider entry.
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
            let mut p = Provider::new("xfade", ToolKind::Pi, base_url);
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
                extra.insert(
                    "compat".to_string(),
                    serde_json::Value::Object(compat.clone()),
                );
            }
            if let Some(models) = prov.get("models") {
                if let Some(first_id) = models
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|m| m.get("id"))
                    .and_then(|v| v.as_str())
                {
                    extra.insert("model".to_string(), json!(first_id));
                }
                extra.insert("models".to_string(), models.clone());
            }
            if !extra.is_empty() {
                p.extra = serde_json::Value::Object(extra);
            }
            return Ok(Some((p, api_key)));
        }
        Ok(None)
    }

    /// Read the current `defaultProvider` from settings.json as the restore target when
    /// switching back to official. Returns None if settings.json is absent or has no
    /// defaultProvider field.
    fn capture_original_state(&self) -> Result<Option<serde_json::Value>> {
        capture_default_provider(&self.settings_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn setup() -> (tempfile::TempDir, PiAdapter) {
        let dir = tempfile::tempdir().unwrap();
        let ad = PiAdapter::new(dir.path());
        (dir, ad)
    }

    fn read_settings(dir: &tempfile::TempDir) -> Value {
        let s = std::fs::read_to_string(dir.path().join(".pi/agent/settings.json")).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn read_models(dir: &tempfile::TempDir) -> Value {
        let s = std::fs::read_to_string(dir.path().join(".pi/agent/models.json")).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn write_initial(dir: &tempfile::TempDir) {
        std::fs::create_dir_all(dir.path().join(".pi/agent")).unwrap();
        std::fs::write(
            dir.path().join(".pi/agent/settings.json"),
            json!({"defaultProvider": "anthropic", "defaultModel": "claude-sonnet-4"}).to_string(),
        )
        .unwrap();
    }

    #[test]
    fn apply_third_party_writes_models_and_switches_default() {
        let (dir, ad) = setup();
        write_initial(&dir);

        let mut p = Provider::new(
            "xfade",
            ToolKind::Pi,
            Some("http://127.0.0.1:9413/v1".into()),
        );
        p.extra = json!({"model": "gpt-4o"});
        ad.apply(&p, Some("sk-test")).unwrap();

        let models = read_models(&dir);
        let xfade = &models["providers"]["xfade"];
        assert_eq!(xfade["baseUrl"], "http://127.0.0.1:9413/v1");
        assert_eq!(xfade["api"], "openai-completions");
        assert_eq!(xfade["models"][0]["id"], "gpt-4o");

        let settings = read_settings(&dir);
        assert_eq!(settings["defaultProvider"], "xfade");
    }

    #[test]
    fn apply_official_restores_default() {
        let (dir, ad) = setup();
        write_initial(&dir);

        // First apply third-party.
        let mut p = Provider::new("xfade", ToolKind::Pi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o", "_original_default_provider": "anthropic"});
        ad.apply(&p, Some("k")).unwrap();

        // Then restore official.
        let official = Provider::new("official", ToolKind::Pi, None);
        // The CLI saves _original_default_provider into extra before calling apply.
        let mut official = official;
        official.extra = json!({"_original_default_provider": "anthropic"});
        ad.apply(&official, None).unwrap();

        let settings = read_settings(&dir);
        assert_eq!(settings["defaultProvider"], "anthropic");
    }

    #[test]
    fn apply_anthropic_messages_strips_v1_suffix() {
        // Pi's Anthropic SDK appends /v1/messages itself, so the written
        // baseUrl must not end with /v1 (would request /v1/v1/messages → 404).
        let (dir, ad) = setup();
        write_initial(&dir);
        let mut p = Provider::new(
            "xfade",
            ToolKind::Pi,
            Some("http://127.0.0.1:24860/v1".into()),
        );
        p.extra = json!({"model": "m", "api": "anthropic-messages"});
        ad.apply(&p, Some("k")).unwrap();

        let models = read_models(&dir);
        assert_eq!(
            models["providers"]["xfade"]["baseUrl"],
            "http://127.0.0.1:24860"
        );
        assert_eq!(models["providers"]["xfade"]["api"], "anthropic-messages");
    }

    #[test]
    fn read_current_returns_xfade_entry() {
        let (_dir, ad) = setup();
        let mut p = Provider::new("xfade", ToolKind::Pi, Some("http://x".into()));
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
        std::fs::create_dir_all(dir.path().join(".pi/agent")).unwrap();
        std::fs::write(
            dir.path().join(".pi/agent/settings.json"),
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
            ToolKind::Pi,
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

        // Re-applying the imported provider must preserve api and model.
        ad.apply(&got, key.as_deref()).unwrap();
        let models = read_models(&dir);
        assert_eq!(models["providers"]["xfade"]["api"], "openai-responses");
        assert_eq!(
            models["providers"]["xfade"]["models"][0]["id"],
            "deepseek-v4-pro"
        );
    }

    #[test]
    fn apply_derives_api_from_protocol_when_extra_api_absent_and_respects_explicit_override() {
        let (dir, ad) = setup();
        // 1. protocol=Responses without extra.api -> openai-responses
        let mut p_resp =
            Provider::new("xfade", ToolKind::Pi, Some("http://127.0.0.1:24860".into()));
        p_resp.protocol = crate::models::ProviderProtocol::Responses;
        p_resp.extra = json!({"model": "deepseek-v4-pro"});
        ad.apply(&p_resp, Some("k")).unwrap();
        assert_eq!(
            read_models(&dir)["providers"]["xfade"]["api"],
            "openai-responses"
        );

        // 2. Explicit extra.api="openai-completions" overrides protocol=Responses
        let mut p_explicit =
            Provider::new("xfade", ToolKind::Pi, Some("http://127.0.0.1:24860".into()));
        p_explicit.protocol = crate::models::ProviderProtocol::Responses;
        p_explicit.extra = json!({"model": "deepseek-v4-pro", "api": "openai-completions"});
        ad.apply(&p_explicit, Some("k")).unwrap();
        assert_eq!(
            read_models(&dir)["providers"]["xfade"]["api"],
            "openai-completions"
        );
    }

    #[test]
    fn apply_gateway_preserves_manual_models_json_api_and_models_when_unset_in_extra() {
        let (dir, ad) = setup();
        std::fs::create_dir_all(dir.path().join(".pi/agent")).unwrap();
        std::fs::write(
            dir.path().join(".pi/agent/models.json"),
            serde_json::to_string_pretty(&json!({
                "providers": {
                    "xfade": {
                        "baseUrl": "http://127.0.0.1:24860/v1",
                        "api": "openai-responses",
                        "apiKey": "old",
                        "models": [{"id": "deepseek-v4-pro"}]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        // Provider without extra.api or extra.model applied in gateway mode
        let p = Provider::new(
            "devops",
            ToolKind::Pi,
            Some("https://upstream.example/v1".into()),
        );
        ad.apply_gateway(&p, "tok-new", 24860).unwrap();

        let models = read_models(&dir);
        assert_eq!(models["providers"]["xfade"]["api"], "openai-responses");
        assert_eq!(
            models["providers"]["xfade"]["models"][0]["id"],
            "deepseek-v4-pro"
        );
        assert_eq!(models["providers"]["xfade"]["apiKey"], "tok-new");
    }

    #[test]
    fn apply_preserves_existing_model_fields_and_writes_context_limits() {
        let (dir, ad) = setup();
        write_initial(&dir);
        std::fs::write(
            dir.path().join(".pi/agent/models.json"),
            serde_json::to_string_pretty(&json!({
                "providers": {
                    "xfade": {
                        "baseUrl": "http://127.0.0.1:24860/v1",
                        "api": "openai-completions",
                        "apiKey": "old",
                        "models": [{
                            "id": "claude-sonnet-5-5",
                            "name": "Sonnet",
                            "reasoning": true,
                            "contextWindow": 1000000,
                            "maxTokens": 128000
                        }]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut p = Provider::new("office", ToolKind::Pi, Some("https://gw.example/v1".into()));
        p.extra = json!({
            "model": "claude-sonnet-5-5",
            "model_list": ["gemini-4-hydrogen", "claude-sonnet-5-5", "zero-limit"],
            "context_window": 1000000,
            "max_tokens": 64000,
            "models": [
                {"id": "claude-sonnet-5-5"},
                {"id": "zero-limit", "contextWindow": 0, "maxTokens": 0}
            ]
        });
        ad.apply(&p, Some("k")).unwrap();

        let models = read_models(&dir);
        let entries = models["providers"]["xfade"]["models"].as_array().unwrap();
        let claude = entries
            .iter()
            .find(|m| m["id"] == "claude-sonnet-5-5")
            .unwrap();
        assert_eq!(claude["name"], "Sonnet");
        assert!(claude.get("reasoning").is_none());
        assert_eq!(claude["contextWindow"], 1000000);
        assert_eq!(claude["maxTokens"], 64000);
        let gemini = entries
            .iter()
            .find(|m| m["id"] == "gemini-4-hydrogen")
            .unwrap();
        assert_eq!(gemini["contextWindow"], 1000000);
        assert_eq!(gemini["maxTokens"], 64000);
        let zero = entries.iter().find(|m| m["id"] == "zero-limit").unwrap();
        assert_eq!(zero["contextWindow"], 1000000);
        assert_eq!(zero["maxTokens"], 64000);
    }
}
