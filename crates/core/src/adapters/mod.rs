pub mod agy;
pub mod aider;
pub mod claude_code;
pub mod cline;
pub mod codex;
pub mod hermes;
pub mod omp;
pub mod openclaw;
pub mod opencode;
pub mod pi;

use crate::error::{CoreError, Result};
use crate::models::{Provider, ToolKind};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub trait ToolAdapter: Send + Sync {
    fn tool(&self) -> ToolKind;
    /// Config files modified on switch (the service layer backs these up).
    fn config_paths(&self) -> Vec<PathBuf>;
    /// Write the provider into the tool config.
    /// `provider.base_url == None` means switch back to official (clear/restore snapshot); api_key is ignored.
    fn apply(&self, provider: &Provider, api_key: Option<&str>) -> Result<()>;

    /// Apply the provider in gateway mode: point the tool to the local loopback proxy
    /// (`http://127.0.0.1:<port>`) and write only the local tool token as credential.
    /// Eliminates raw upstream API keys from client configuration files on disk.
    fn apply_gateway(&self, provider: &Provider, local_token: &str, port: u16) -> Result<()> {
        let loopback_url = format!("http://127.0.0.1:{port}");
        let mut gateway_p = provider.clone();
        gateway_p.base_url = Some(loopback_url);
        self.apply(&gateway_p, Some(local_token))
    }

    /// Read the tool's currently-active config (used for the first import); returns Ok(None) when there's no third-party config.
    /// Returns (provider, api_key); api_key may be None (when the secret can't be read).
    fn read_current(&self) -> Result<Option<(Provider, Option<String>)>>;

    /// Return the "original state" to restore when switching back to official, stored as a
    /// JSON object in `provider.extra` (keys use a `_` prefix, e.g. `_original_default_provider`).
    ///
    /// Defaults to `None`: claude_code/codex/opencode switch to official by "clearing env/model_provider",
    /// so they don't need to restore a field. OMP/Pi need to restore `defaultProvider`, so they override this to read the current value.
    ///
    /// Only called on the "first switch to third-party" when the current active provider has not saved the original state yet
    /// (see `service::Core::patch_original_capture`), to avoid overwriting the saved original value on every switch.
    fn capture_original_state(&self) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }
}

pub fn adapter_for(tool: ToolKind, home: &Path) -> Box<dyn ToolAdapter> {
    match tool {
        ToolKind::ClaudeCode => Box::new(claude_code::ClaudeCodeAdapter::new(home)),
        ToolKind::Codex => Box::new(codex::CodexAdapter::new(home)),
        ToolKind::OpenCode => Box::new(opencode::OpenCodeAdapter::new(home)),
        ToolKind::Pi => Box::new(pi::PiAdapter::new(home)),
        ToolKind::OhMyPi => Box::new(omp::OmpAdapter::new(home)),
        ToolKind::Aider => Box::new(aider::AiderAdapter::new(home)),
        ToolKind::Cline => Box::new(cline::ClineAdapter::new(home)),
        ToolKind::Hermes => Box::new(hermes::HermesAdapter::new(home)),
        ToolKind::OpenClaw => Box::new(openclaw::OpenClawAdapter::new(home)),
        ToolKind::Agy => Box::new(agy::AgyAdapter::new(home)),
    }
}

/// Atomic write via temp file + rename; auto-creates parent directories.
/// Client configs can embed API keys, so the file is created owner-only (0600).
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    crate::fsutil::write_private(path, contents)?;
    Ok(())
}

/// Load a JSON object file, returning `{}` when the file is absent.
/// Errors if the top-level value is not an object.
pub(crate) fn load_json_or_empty(path: &Path) -> Result<Value> {
    load_object_or_empty(path, |s| serde_json::from_str(s).map_err(|e| e.to_string()))
}

/// Like [`load_json_or_empty`], but parses JSON5 (comments, trailing commas,
/// unquoted keys, single quotes) — for tools whose native config format is JSON5
/// (OpenClaw). A plain-JSON file parses identically; only hand-edited configs
/// that use JSON5 extensions reach this path.
pub(crate) fn load_json5_or_empty(path: &Path) -> Result<Value> {
    load_object_or_empty(path, |s| {
        json5::from_str::<Value>(s).map_err(|e| e.to_string())
    })
}

fn load_object_or_empty(
    path: &Path,
    parse: impl Fn(&str) -> std::result::Result<Value, String>,
) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(s) => {
            let v = parse(&s).map_err(|msg| CoreError::ConfigParse {
                path: path.display().to_string(),
                msg,
            })?;
            if !v.is_object() {
                return Err(CoreError::ConfigParse {
                    path: path.display().to_string(),
                    msg: "top-level is not an object".into(),
                });
            }
            Ok(v)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

/// Save a JSON value as pretty-printed JSON with a trailing newline.
pub(crate) fn save_json_pretty(path: &Path, doc: &Value) -> Result<()> {
    atomic_write(
        path,
        format!("{}\n", serde_json::to_string_pretty(doc)?).as_bytes(),
    )
}

/// Model ids a provider exposes, default first.
///
/// `extra.model` (the default) leads, then `extra.model_list` (xfade-owned,
/// array of strings), then ids already present in the tool-native `extra.models`
/// — an array of `{id}` (Pi/OMP) or strings, or an `{id: {...}}` map
/// (OpenCode) — so an imported provider keeps its models instead of falling
/// back to a default. Blanks and duplicates are dropped and the order is
/// preserved, so callers can write the result straight into a tool's model
/// registry. A provider with only `model` yields a single-entry list, which is
/// what every adapter wrote before multi-model support.
pub fn model_ids(extra: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        let id = id.trim();
        if !id.is_empty() && !out.iter().any(|e| e == id) {
            out.push(id.to_string());
        }
    };
    if let Some(model) = extra.get("model").and_then(|v| v.as_str()) {
        push(model);
    }
    if let Some(list) = extra.get("model_list").and_then(|v| v.as_array()) {
        for item in list {
            if let Some(id) = item.as_str() {
                push(id);
            }
        }
    }
    match extra.get("models") {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                    push(id);
                } else if let Some(id) = item.as_str() {
                    push(id);
                }
            }
        }
        Some(Value::Object(map)) => {
            for id in map.keys() {
                push(id);
            }
        }
        _ => {}
    }
    out
}

/// The entry a tool-native `extra.models` array already holds for `id`, so a
/// registered model keeps the fields the tool wrote (name, context window)
/// instead of being replaced by a synthesized one.
pub(crate) fn native_model_entry(native: Option<&Vec<Value>>, id: &str) -> Option<Value> {
    native?
        .iter()
        .find(|entry| {
            entry
                .get("id")
                .and_then(|v| v.as_str())
                .or_else(|| entry.as_str())
                .map(str::trim)
                == Some(id)
        })
        .cloned()
}

/// Parse a positive `u32` from `extra[key]`.
pub(crate) fn positive_extra_u32(extra: &Value, key: &str) -> Option<u32> {
    extra
        .get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n as u64))
        })
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
}

/// Return whether `obj[key]` holds a positive integer.
pub(crate) fn has_positive_u64(obj: &serde_json::Map<String, Value>, key: &str) -> bool {
    obj.get(key)
        .is_some_and(|v| v.as_u64().is_some_and(|n| n > 0))
}

/// Thinking-related keys inside model-level `compat` that must be stripped
/// when merging over an existing client config entry from a previous provider.
pub(crate) const MODEL_THINKING_COMPAT_KEYS: &[&str] = &[
    "thinkingFormat",
    "supportsReasoningEffort",
    "chatTemplateKwargs",
    "chatTemplateArgs",
    "thinkingTokenBudgetField",
    "supportsThinkingTokenBudget",
    "forceAdaptiveThinking",
    "allowEmptySignature",
    "supportsMidConvoEffort",
    "thinkingConfig",
    "supportsReasoningReplay",
    "requiresReasoningContentOnAssistantMessages",
];

fn strip_thinking_fields(obj: &mut serde_json::Map<String, Value>) {
    obj.remove("reasoning");
    obj.remove("thinkingLevelMap");
    let remove_compat = match obj.get_mut("compat").and_then(|v| v.as_object_mut()) {
        Some(compat) => {
            for key in MODEL_THINKING_COMPAT_KEYS {
                compat.remove(*key);
            }
            compat.is_empty()
        }
        None => false,
    };
    if remove_compat {
        obj.remove("compat");
    }
}

pub(crate) fn merge_pi_style_model_entries(
    ids: &[String],
    native: Option<&Vec<Value>>,
    existing: Option<&Vec<Value>>,
    extra_cw: Option<u32>,
    extra_max_tokens: Option<u32>,
    include_name: bool,
) -> Vec<Value> {
    ids.iter()
        .map(|id| {
            let mut entry = native_model_entry(existing, id)
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({ "id": id }));
            let obj = entry.as_object_mut().expect("entry is object");
            // The fixed xfade entry may belong to a different upstream provider.
            obj.remove("contextWindow");
            obj.remove("maxTokens");
            strip_thinking_fields(obj);
            if let Some(extra_entry) = native_model_entry(native, id).filter(|v| v.is_object()) {
                let extra_obj = extra_entry.as_object().unwrap();
                for (k, v) in extra_obj {
                    if k == "compat" {
                        if let Some(new_compat) = v.as_object() {
                            let compat_entry =
                                obj.entry("compat".to_string()).or_insert_with(|| json!({}));
                            if let Some(existing_compat) = compat_entry.as_object_mut() {
                                existing_compat.extend(new_compat.clone());
                            } else {
                                *compat_entry = v.clone();
                            }
                            continue;
                        }
                    }
                    obj.insert(k.clone(), v.clone());
                }
            }
            obj.insert("id".to_string(), json!(id));
            if include_name {
                obj.entry("name".to_string()).or_insert_with(|| json!(id));
            }
            for (key, fallback) in [("contextWindow", extra_cw), ("maxTokens", extra_max_tokens)] {
                if !has_positive_u64(obj, key) {
                    if let Some(limit) = fallback {
                        obj.insert(key.to_string(), json!(limit));
                    } else if obj.contains_key(key) {
                        obj.remove(key);
                    }
                }
            }
            entry
        })
        .collect()
}

/// Read the current `defaultProvider` from a settings.json file as the restore target
/// when switching back to official. Returns None when the field is absent.
pub(crate) fn capture_default_provider(settings_path: &Path) -> Result<Option<Value>> {
    let settings = load_json_or_empty(settings_path)?;
    if let Some(dp) = settings.get("defaultProvider").and_then(|v| v.as_str()) {
        return Ok(Some(json!({ "_original_default_provider": dp })));
    }
    Ok(None)
}

/// If `base_url` is a bare host (no path, e.g. `http://host:3000`), append the
/// standard `/v1` prefix — OpenAI- and Anthropic-compatible APIs live under
/// `/v1`, and a bare-host URL otherwise hits the gateway's web UI, which
/// returns 200 HTML and breaks streaming clients with cryptic errors.
// ponytail: heuristic; gateways with a non-/v1 API path (e.g. /v1beta/openai)
// must spell out the full path in their provider base_url.
pub(crate) fn with_v1_if_bare_host(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let host = base.split_once("://").map(|(_, r)| r).unwrap_or(base);
    if host.contains('/') {
        base.to_string()
    } else {
        format!("{base}/v1")
    }
}

/// Adjust a provider base_url for the wire protocol a Pi-style client (`api`
/// field in models.json) will use. OpenAI SDKs append `/chat/completions` or
/// `/responses` to the base, so a bare host needs a `/v1` suffix; the Anthropic
/// SDK appends `/v1/messages` itself, so a `/v1` suffix must be stripped.
pub(crate) fn client_base_url(base: &str, api: &str) -> String {
    let base = base.trim_end_matches('/');
    if api == "anthropic-messages" {
        return base.strip_suffix("/v1").unwrap_or(base).to_string();
    }
    with_v1_if_bare_host(base)
}

pub(crate) fn default_pi_style_api(protocol: crate::models::ProviderProtocol) -> &'static str {
    match protocol {
        crate::models::ProviderProtocol::Responses => "openai-responses",
        crate::models::ProviderProtocol::Messages => "anthropic-messages",
        crate::models::ProviderProtocol::Chat | crate::models::ProviderProtocol::Gemini => {
            "openai-completions"
        }
    }
}

pub(crate) fn protocol_from_pi_style_api(api: &str) -> crate::models::ProviderProtocol {
    match api.trim() {
        "openai-responses" => crate::models::ProviderProtocol::Responses,
        "anthropic-messages" => crate::models::ProviderProtocol::Messages,
        "google-generative-ai" | "google-gemini" => crate::models::ProviderProtocol::Gemini,
        _ => crate::models::ProviderProtocol::Chat,
    }
}

pub(crate) fn is_loopback_base_url(url: &str) -> bool {
    let authority = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("");
    authority == "127.0.0.1"
        || authority.starts_with("127.0.0.1:")
        || authority == "localhost"
        || authority.starts_with("localhost:")
        || authority == "[::1]"
        || authority.starts_with("[::1]:")
}

/// Resolve the Pi-style client `api` field for Pi / OMP / OpenClaw configs:
/// explicit `provider.extra["api"]` always wins; otherwise, in loopback gateway
/// mode preserve an existing config `api` so manual edits survive provider
/// switches, or derive the default from `provider.protocol`.
pub(crate) fn resolve_pi_style_api(
    provider: &Provider,
    base_url: &str,
    existing_api: Option<&str>,
) -> String {
    if let Some(explicit) = provider
        .extra
        .get("api")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return explicit.to_string();
    }
    if is_loopback_base_url(base_url) {
        if let Some(existing) = existing_api.map(str::trim).filter(|s| !s.is_empty()) {
            return existing.to_string();
        }
    }
    default_pi_style_api(provider.protocol).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_entry_limits_use_only_current_provider_metadata() {
        let ids = vec!["shared".to_string()];
        let existing = vec![json!({
            "id": "shared",
            "name": "Friendly",
            "reasoning": true,
            "thinkingLevelMap": {"max": "max"},
            "compat": {
                "thinkingFormat": "deepseek",
                "forceAdaptiveThinking": true,
                "requiresReasoningContentOnAssistantMessages": false,
                "supportsStrictMode": true
            },
            "contextWindow": 1_000_000,
            "maxTokens": 128_000
        })];
        for invalid in [Value::Null, json!(0), json!(-1), json!("bad")] {
            let native =
                vec![json!({"id": "shared", "contextWindow": invalid, "maxTokens": invalid})];
            for fallback in [None, Some(64_000)] {
                let merged = merge_pi_style_model_entries(
                    &ids,
                    Some(&native),
                    Some(&existing),
                    fallback,
                    fallback,
                    true,
                );
                assert_eq!(merged[0]["name"], "Friendly");
                assert!(merged[0].get("reasoning").is_none());
                assert!(merged[0].get("thinkingLevelMap").is_none());
                assert_eq!(merged[0]["compat"], json!({"supportsStrictMode": true}));
                for key in ["contextWindow", "maxTokens"] {
                    match fallback {
                        Some(limit) => assert_eq!(merged[0][key], limit),
                        None => assert!(merged[0].get(key).is_none()),
                    }
                }
            }
        }
        let native = vec![json!({"id": "shared", "contextWindow": 200_000, "maxTokens": 32_000})];
        let mut existing = existing;
        for _ in 0..2 {
            let merged = merge_pi_style_model_entries(
                &ids,
                Some(&native),
                Some(&existing),
                Some(100_000),
                Some(16_000),
                true,
            );
            assert_eq!(merged[0]["contextWindow"], 200_000);
            assert_eq!(merged[0]["maxTokens"], 32_000);
            assert!(merged[0].get("reasoning").is_none());
            assert_eq!(merged[0]["compat"], json!({"supportsStrictMode": true}));
            existing = merged;
        }
    }

    #[test]
    fn atomic_write_creates_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a/b/c.json");
        atomic_write(&target, b"{}").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"{}");
    }

    #[test]
    fn atomic_write_overwrites_and_leaves_no_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("c.json");
        atomic_write(&target, b"1").unwrap();
        atomic_write(&target, b"2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"2");
        assert!(!dir.path().join("c.tmp-xfade").exists());
    }

    #[test]
    fn model_ids_puts_default_first_and_dedupes() {
        let extra = json!({"model": "b", "model_list": ["a", "b", "  ", "c"]});
        assert_eq!(model_ids(&extra), vec!["b", "a", "c"]);
        assert_eq!(model_ids(&json!({"model": "solo"})), vec!["solo"]);
        assert!(model_ids(&json!({})).is_empty());
        // Pi/OMP import shape: extra.models is an array of {id}.
        assert_eq!(
            model_ids(&json!({"models": [{"id": "pi-1"}]})),
            vec!["pi-1"]
        );
        // OpenCode import shape: extra.models is an {id: {...}} map.
        assert_eq!(
            model_ids(&json!({"models": {"oc-1": {}, "oc-2": {"name": "x"}}})),
            vec!["oc-1", "oc-2"]
        );
        // A hand-edited array of plain strings.
        assert_eq!(model_ids(&json!({"models": ["s-1"]})), vec!["s-1"]);
    }

    #[test]
    fn pi_registers_every_model_in_model_list() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::Pi, dir.path());
        let mut p = Provider::new("xfade", ToolKind::Pi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o", "model_list": ["gpt-4o", "kimi-k2.5"]});
        ad.apply(&p, Some("k")).unwrap();

        let doc = load_json_or_empty(&dir.path().join(".pi/agent/models.json")).unwrap();
        let ids: Vec<&str> = doc["providers"]["xfade"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["gpt-4o", "kimi-k2.5"]);
    }

    #[test]
    fn omp_registers_every_model_in_model_list() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::OhMyPi, dir.path());
        let mut p = Provider::new("xfade", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o", "model_list": ["kimi-k2.5"]});
        ad.apply(&p, Some("k")).unwrap();

        let text = std::fs::read_to_string(dir.path().join(".omp/agent/models.yml")).unwrap();
        let yaml: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let doc: Value = serde_json::to_value(yaml).unwrap();
        let ids: Vec<&str> = doc["providers"]["xfade"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["gpt-4o", "kimi-k2.5"]);
    }

    #[test]
    fn opencode_registers_every_model_in_model_list() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::OpenCode, dir.path());
        let mut p = Provider::new("kimi", ToolKind::OpenCode, Some("https://x".into()));
        p.extra = json!({"model": "kimi-k2.5", "model_list": ["kimi-k2-thinking"]});
        ad.apply(&p, Some("k")).unwrap();

        let doc = load_json_or_empty(&dir.path().join(".config/opencode/opencode.json")).unwrap();
        let models = &doc["provider"]["kimi"]["models"];
        assert_eq!(models["kimi-k2.5"]["name"], "kimi-k2.5");
        assert_eq!(models["kimi-k2-thinking"]["name"], "kimi-k2-thinking");
    }

    #[test]
    fn opencode_keeps_hand_written_models_map_entries() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::OpenCode, dir.path());
        let mut p = Provider::new("kimi", ToolKind::OpenCode, Some("https://x".into()));
        p.extra = json!({"models": {"kimi-k2.5": {"name": "Kimi"}}});
        ad.apply(&p, Some("k")).unwrap();

        let doc = load_json_or_empty(&dir.path().join(".config/opencode/opencode.json")).unwrap();
        assert_eq!(
            doc["provider"]["kimi"]["models"]["kimi-k2.5"]["name"],
            "Kimi"
        );
    }

    #[test]
    fn openclaw_registers_every_model_but_keeps_primary() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::OpenClaw, dir.path());
        let mut p = Provider::new(
            "kimi",
            ToolKind::OpenClaw,
            Some("http://127.0.0.1:24860".into()),
        );
        p.extra = json!({"model": "glm-5", "model_list": ["glm-5-air"]});
        ad.apply(&p, Some("k")).unwrap();

        let doc = load_json_or_empty(&dir.path().join(".openclaw/openclaw.json")).unwrap();
        let ids: Vec<&str> = doc["models"]["providers"]["xfade"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["glm-5", "glm-5-air"]);
        assert_eq!(doc["agents"]["defaults"]["model"]["primary"], "xfade/glm-5");
    }

    #[test]
    fn agy_registers_every_model_but_keeps_selected_one() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::Agy, dir.path());
        let mut p = Provider::new("relay", ToolKind::Agy, Some("https://gw.example/".into()));
        p.extra = json!({"model": "gemini-4-hydrogen", "model_list": ["gemini-4-lite"]});
        ad.apply(&p, Some("k")).unwrap();

        let doc =
            load_json_or_empty(&dir.path().join(".gemini/antigravity-cli/settings.json")).unwrap();
        assert_eq!(doc["model"], "gemini-4-hydrogen");
        let custom = &doc["customModelsConfig"]["customModels"];
        assert_eq!(
            custom["gemini-4-hydrogen"]["modelName"],
            "gemini-4-hydrogen"
        );
        assert_eq!(custom["gemini-4-lite"]["modelName"], "gemini-4-lite");
    }

    #[test]
    fn cline_registers_every_model_but_keeps_default() {
        let dir = tempfile::tempdir().unwrap();
        let ad = adapter_for(ToolKind::Cline, dir.path());
        let mut p = Provider::new(
            "relay",
            ToolKind::Cline,
            Some("http://127.0.0.1:24860".into()),
        );
        p.extra = json!({"model": "glm-5", "model_list": ["glm-5-air"]});
        ad.apply(&p, Some("k")).unwrap();

        let doc = load_json_or_empty(&dir.path().join(".cline/data/settings/models.json")).unwrap();
        let provider = &doc["providers"]["openai-compatible"];
        assert_eq!(provider["provider"]["defaultModelId"], "glm-5");
        assert_eq!(provider["models"]["glm-5"]["name"], "glm-5");
        assert_eq!(provider["models"]["glm-5-air"]["name"], "glm-5-air");
    }
}
