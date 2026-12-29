//! Normalized model reasoning capabilities, discovery parsers, and client projections.

use crate::models::ProviderProtocol;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const CANONICAL_EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max"];
const CANONICAL_THINKING_TYPES: &[&str] = &["adaptive", "enabled", "disabled"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReasoningBudget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// Normalized reasoning capability persisted in `provider_catalog.capabilities`
/// under the `{"reasoning": ...}` envelope.
///
/// Field declaration order is intentionally fixed so serialized JSON is
/// byte-stable across identical capabilities (required by SQLite
/// `COUNT(DISTINCT capabilities)` aggregation).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReasoningCapability {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<ReasoningBudget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mandatory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_types: Option<Vec<String>>,
    /// Set to `Some(true)` only when the upstream explicitly confirms
    /// `adaptive` is supported AND `enabled` is not supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adaptive_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CatalogCapabilitiesEnvelope {
    reasoning: ReasoningCapability,
}

impl ReasoningCapability {
    /// Normalize contradictory/invalid fields and return `None` when no
    /// usable capability signal remains.
    pub fn normalize(mut self, max_output_tokens: Option<u32>) -> Option<Self> {
        if self.supported == Some(false) {
            return Some(Self {
                supported: Some(false),
                ..Self::default()
            });
        }

        if self.mandatory == Some(true) {
            self.toggle = Some(false);
        }

        self.efforts = self.efforts.and_then(|vals| {
            if vals.is_empty() {
                // Preserve explicit empty array distinct from absent/null.
                return Some(Vec::new());
            }
            let filtered = normalize_ordered(&vals, CANONICAL_EFFORTS);
            if filtered.is_empty() {
                None
            } else {
                Some(filtered)
            }
        });

        self.default_effort = self
            .default_effort
            .as_deref()
            .and_then(canonical_effort)
            .map(str::to_string);

        self.thinking_types = self.thinking_types.and_then(|vals| {
            let filtered = normalize_ordered(&vals, CANONICAL_THINKING_TYPES);
            if filtered.is_empty() {
                None
            } else {
                Some(filtered)
            }
        });

        if self.adaptive_only != Some(true) {
            self.adaptive_only = None;
        }

        self.budget = self
            .budget
            .and_then(|b| normalize_budget(b, max_output_tokens));

        if self.is_empty() {
            None
        } else {
            Some(self)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.supported.is_none()
            && self.toggle.is_none()
            && self.efforts.is_none()
            && self.budget.is_none()
            && self.mandatory.is_none()
            && self.default_effort.is_none()
            && self.thinking_types.is_none()
            && self.adaptive_only.is_none()
    }

    /// Serialize into the canonical `{"reasoning": ...}` JSON string for
    /// `provider_catalog.capabilities`.
    pub fn to_catalog_json(&self) -> Option<String> {
        let normalized = self.clone().normalize(None)?;
        serde_json::to_string(&CatalogCapabilitiesEnvelope {
            reasoning: normalized,
        })
        .ok()
    }

    /// Parse a persisted `provider_catalog.capabilities` string. Returns `None`
    /// for legacy non-JSON text (e.g. `'kept'`), invalid JSON, missing
    /// `reasoning`, or empty capability objects.
    pub fn from_catalog_json(raw: &str) -> Option<Self> {
        let env: CatalogCapabilitiesEnvelope = serde_json::from_str(raw).ok()?;
        env.reasoning.normalize(None)
    }

    /// Build Pi's `thinkingLevelMap` overrides implied by this capability.
    ///
    /// - `mandatory == true` or `toggle == false` always sets `"off": null`
    ///   even when `efforts` is absent.
    /// - When `efforts` is `Some(list)` (including explicit empty `[]`),
    ///   unsupported levels in `minimal..=high` are set to `null`; `xhigh` and
    ///   `max` are emitted as strings only when present in `list`.
    pub fn pi_thinking_level_map(&self) -> Option<Map<String, Value>> {
        if self.supported == Some(false) {
            return None;
        }
        let mut map = Map::new();
        if self.mandatory == Some(true) || self.toggle == Some(false) {
            map.insert("off".to_string(), Value::Null);
        }
        if let Some(efforts) = &self.efforts {
            for lvl in ["minimal", "low", "medium", "high"] {
                if !efforts.iter().any(|e| e == lvl) {
                    map.insert(lvl.to_string(), Value::Null);
                }
            }
            for opt_in in ["xhigh", "max"] {
                if efforts.iter().any(|e| e == opt_in) {
                    map.insert(opt_in.to_string(), json!(opt_in));
                }
            }
        }
        if map.is_empty() {
            None
        } else {
            Some(map)
        }
    }

    /// Whether this capability strictly requires adaptive thinking on
    /// Anthropic Messages (supported `adaptive`, explicitly unsupported `enabled`).
    pub fn is_adaptive_only(&self) -> bool {
        self.supported == Some(true) && self.adaptive_only == Some(true)
    }

    /// Build OpenCode 1.19.5 v1 `reasoning_options` array items.
    pub fn opencode_reasoning_options(&self) -> Option<Vec<Value>> {
        if self.supported == Some(false) {
            return None;
        }
        let mut out = Vec::new();
        if self.toggle == Some(true) && self.mandatory != Some(true) {
            out.push(json!({ "type": "toggle" }));
        }
        if let Some(efforts) = &self.efforts {
            // Preserve explicit empty `[]` so OpenCode 1.19.5 produces empty
            // variants instead of falling back to default low/medium/high.
            out.push(json!({ "type": "effort", "values": efforts }));
        }
        if let Some(budget) = &self.budget {
            let mut obj = Map::new();
            obj.insert("type".to_string(), json!("budget_tokens"));
            if let Some(min) = budget.min {
                obj.insert("min".to_string(), json!(min));
            }
            if let Some(max) = budget.max {
                obj.insert("max".to_string(), json!(max));
            }
            if obj.len() > 1 {
                out.push(Value::Object(obj));
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

/// Extract normalized reasoning capability from a single `/v1/models` JSON item.
///
/// Discovery order:
/// 1. Anthropic `capabilities.thinking` / `capabilities.effort`
/// 2. OpenRouter `reasoning` object / `supported_parameters`
/// 3. models.dev / OpenCode `reasoning` bool + `reasoning_options`
/// 4. Otherwise `None` (never infer from model ID).
pub fn parse_model_reasoning_capability(
    item: &Value,
    max_output_tokens: Option<u32>,
) -> Option<ReasoningCapability> {
    if !item.is_object() {
        return None;
    }
    if let Some(cap) = parse_anthropic_capability(item) {
        return cap.normalize(max_output_tokens);
    }
    if let Some(cap) = parse_openrouter_capability(item) {
        return cap.normalize(max_output_tokens);
    }
    if let Some(cap) = parse_models_dev_capability(item) {
        return cap.normalize(max_output_tokens);
    }
    None
}

fn parse_anthropic_capability(item: &Value) -> Option<ReasoningCapability> {
    let caps = item.get("capabilities")?.as_object()?;
    let thinking = caps.get("thinking").and_then(|v| v.as_object());
    let effort = caps.get("effort").and_then(|v| v.as_object());
    if thinking.is_none() && effort.is_none() {
        return None;
    }

    let mut out = ReasoningCapability::default();
    if let Some(t) = thinking {
        if let Some(supported) = t.get("supported").and_then(|v| v.as_bool()) {
            out.supported = Some(supported);
        }
        if let Some(types) = t.get("types").and_then(|v| v.as_object()) {
            let mut supported_types = Vec::new();
            let mut adaptive_supported = None;
            let mut enabled_supported = None;
            for key in CANONICAL_THINKING_TYPES {
                if let Some(s) = types
                    .get(*key)
                    .and_then(|v| v.get("supported"))
                    .and_then(|v| v.as_bool())
                {
                    if *key == "adaptive" {
                        adaptive_supported = Some(s);
                    } else if *key == "enabled" {
                        enabled_supported = Some(s);
                    }
                    if s {
                        supported_types.push((*key).to_string());
                        if out.supported.is_none() {
                            out.supported = Some(true);
                        }
                    } else if *key == "disabled" {
                        out.mandatory = Some(true);
                        out.toggle = Some(false);
                    }
                }
            }
            if !supported_types.is_empty() {
                out.thinking_types = Some(supported_types);
            }
            if types
                .get("disabled")
                .and_then(|v| v.get("supported"))
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                out.toggle = Some(true);
            }
            if adaptive_supported == Some(true) && enabled_supported == Some(false) {
                out.adaptive_only = Some(true);
            }
        }
    }

    if let Some(eff) = effort {
        let effort_enabled = eff.get("supported").and_then(|v| v.as_bool());
        if effort_enabled != Some(false) {
            let mut seen_any_flag = false;
            let mut supported_efforts = Vec::new();
            for key in ["low", "medium", "high", "xhigh", "max"] {
                if let Some(s) = eff
                    .get(key)
                    .and_then(|v| v.get("supported"))
                    .and_then(|v| v.as_bool())
                {
                    seen_any_flag = true;
                    if s {
                        supported_efforts.push(key.to_string());
                        if out.supported.is_none() {
                            out.supported = Some(true);
                        }
                    }
                }
            }
            if seen_any_flag {
                out.efforts = Some(supported_efforts);
            }
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn parse_openrouter_capability(item: &Value) -> Option<ReasoningCapability> {
    if let Some(r) = item.get("reasoning").and_then(|v| v.as_object()) {
        let mut out = ReasoningCapability {
            supported: Some(true),
            ..ReasoningCapability::default()
        };
        if let Some(raw_efforts) = r.get("supported_efforts") {
            match raw_efforts {
                Value::Null => out.efforts = None,
                Value::Array(arr) => out.efforts = parse_effort_array(arr),
                _ => out.efforts = None,
            }
        }
        if let Some(mandatory) = r.get("mandatory").and_then(|v| v.as_bool()) {
            out.mandatory = Some(mandatory);
            if mandatory {
                out.toggle = Some(false);
            }
        }
        if let Some(def) = r.get("default_effort").and_then(|v| v.as_str()) {
            out.default_effort = canonical_effort(def).map(str::to_string);
        }
        return Some(out);
    }

    if let Some(params) = item.get("supported_parameters").and_then(|v| v.as_array()) {
        let mentions_reasoning = params.iter().any(|p| {
            matches!(
                p.as_str().map(str::trim),
                Some("reasoning" | "reasoning_effort")
            )
        });
        if mentions_reasoning {
            return Some(ReasoningCapability {
                supported: Some(true),
                ..ReasoningCapability::default()
            });
        }
    }
    None
}

fn parse_models_dev_capability(item: &Value) -> Option<ReasoningCapability> {
    let reasoning_bool = item.get("reasoning").and_then(|v| v.as_bool());
    let options = item.get("reasoning_options").and_then(|v| v.as_array());
    if reasoning_bool.is_none() && options.is_none() {
        return None;
    }

    let mut out = ReasoningCapability {
        supported: reasoning_bool,
        ..ReasoningCapability::default()
    };

    if let Some(opts) = options {
        for opt in opts {
            let Some(obj) = opt.as_object() else {
                continue;
            };
            match obj.get("type").and_then(|v| v.as_str()).map(str::trim) {
                Some("toggle") => {
                    out.toggle = Some(true);
                    if out.supported.is_none() {
                        out.supported = Some(true);
                    }
                }
                Some("effort") => {
                    if let Some(arr) = obj.get("values").and_then(|v| v.as_array()) {
                        out.efforts = parse_effort_array(arr);
                        if out.supported.is_none() {
                            out.supported = Some(true);
                        }
                    }
                }
                Some("budget_tokens") => {
                    let min = obj.get("min").and_then(positive_u32_exact);
                    let max = obj.get("max").and_then(positive_u32_exact);
                    if min.is_some() || max.is_some() {
                        out.budget = Some(ReasoningBudget { min, max });
                        if out.supported.is_none() {
                            out.supported = Some(true);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn parse_effort_array(arr: &[Value]) -> Option<Vec<String>> {
    if arr.is_empty() {
        return Some(Vec::new());
    }
    let collected: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .filter_map(canonical_effort)
        .map(str::to_string)
        .collect();
    if collected.is_empty() {
        None
    } else {
        Some(normalize_ordered(&collected, CANONICAL_EFFORTS))
    }
}

fn canonical_effort(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim().to_ascii_lowercase();
    CANONICAL_EFFORTS
        .iter()
        .copied()
        .find(|e| *e == trimmed.as_str())
}

fn normalize_ordered(values: &[String], order: &[&'static str]) -> Vec<String> {
    order
        .iter()
        .filter(|target| values.iter().any(|v| v.trim().eq_ignore_ascii_case(target)))
        .map(|target| (*target).to_string())
        .collect()
}

fn positive_u32_exact(val: &Value) -> Option<u32> {
    let raw = val.as_u64()?;
    if raw == 0 {
        return None;
    }
    u32::try_from(raw).ok()
}

fn normalize_budget(
    budget: ReasoningBudget,
    max_output_tokens: Option<u32>,
) -> Option<ReasoningBudget> {
    let mut min = budget.min.filter(|v| *v > 0);
    let mut max = budget.max.filter(|v| *v > 0);
    if let (Some(lo), Some(hi)) = (min, max) {
        if lo > hi {
            return None;
        }
    }
    if let Some(cap) = max_output_tokens {
        if min.is_some_and(|lo| lo > cap) {
            min = None;
        }
        if max.is_some_and(|hi| hi > cap) {
            max = None;
        }
    }
    if min.is_none() && max.is_none() {
        None
    } else {
        Some(ReasoningBudget { min, max })
    }
}

/// Infer the minimal necessary provider-level Chat `compat` for Pi from the
/// **original** upstream URL and protocol (before `apply_gateway` rewrites
/// `base_url` to loopback).
///
/// Only runs when `protocol == ProviderProtocol::Chat` AND
/// `effective_api == "openai-completions"` (explicitly excluding `Gemini`,
/// `Messages`, `Responses`, and mismatched `extra.api` overrides).
pub fn infer_pi_chat_compat(
    original_base_url: Option<&str>,
    protocol: ProviderProtocol,
    effective_api: &str,
    has_confirmed_reasoning: bool,
) -> Option<Map<String, Value>> {
    if protocol != ProviderProtocol::Chat || effective_api != "openai-completions" {
        return None;
    }
    let host = original_base_url.and_then(normalized_hostname);
    let mut compat = Map::new();
    match host.as_deref() {
        Some(h) if host_matches(h, "openrouter.ai") => {
            compat.insert("thinkingFormat".to_string(), json!("openrouter"));
            compat.insert("supportsReasoningEffort".to_string(), json!(true));
        }
        Some(h) if host_matches(h, "deepseek.com") => {
            compat.insert("thinkingFormat".to_string(), json!("deepseek"));
            compat.insert("supportsReasoningEffort".to_string(), json!(true));
            compat.insert("supportsStore".to_string(), json!(false));
            compat.insert("maxTokensField".to_string(), json!("max_tokens"));
            compat.insert(
                "requiresReasoningContentOnAssistantMessages".to_string(),
                json!(true),
            );
        }
        Some(h)
            if host_matches(h, "dashscope.aliyuncs.com")
                || host_matches(h, "dashscope-intl.aliyuncs.com")
                || host_matches(h, "dashscope-us.aliyuncs.com") =>
        {
            compat.insert("thinkingFormat".to_string(), json!("qwen"));
            compat.insert("supportsReasoningEffort".to_string(), json!(false));
        }
        Some(h) if host_matches(h, "api.z.ai") || host_matches(h, "open.bigmodel.cn") => {
            compat.insert("thinkingFormat".to_string(), json!("zai"));
            compat.insert("supportsReasoningEffort".to_string(), json!(false));
            compat.insert("supportsStore".to_string(), json!(false));
            compat.insert("maxTokensField".to_string(), json!("max_tokens"));
        }
        Some(h) if host_matches(h, "api.together.ai") || host_matches(h, "api.together.xyz") => {
            compat.insert("thinkingFormat".to_string(), json!("together"));
            compat.insert("supportsReasoningEffort".to_string(), json!(false));
            compat.insert("supportsStore".to_string(), json!(false));
            compat.insert("maxTokensField".to_string(), json!("max_tokens"));
        }
        _ if has_confirmed_reasoning => {
            // Option A: unknown Chat hosts only get the OpenAI fallback when
            // at least one configured model explicitly confirmed reasoning.
            compat.insert("thinkingFormat".to_string(), json!("openai"));
            compat.insert("supportsReasoningEffort".to_string(), json!(true));
        }
        _ => return None,
    }
    Some(compat)
}

fn normalized_hostname(raw_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw_url.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_matching_enforces_domain_boundaries_and_ignores_paths() {
        assert_eq!(
            infer_pi_chat_compat(
                Some("https://API.DEEPSEEK.COM/v1"),
                ProviderProtocol::Chat,
                "openai-completions",
                false
            )
            .unwrap()["thinkingFormat"],
            "deepseek"
        );
        // Subdomain of openrouter.ai matches.
        assert_eq!(
            infer_pi_chat_compat(
                Some("https://eu.openrouter.ai/api/v1"),
                ProviderProtocol::Chat,
                "openai-completions",
                false
            )
            .unwrap()["thinkingFormat"],
            "openrouter"
        );
        // Lookalike host / path / query must NOT match.
        for misleading in [
            "https://not-deepseek.com/v1",
            "https://proxy.example/api.deepseek.com/v1",
            "https://proxy.example/v1?upstream=openrouter.ai",
            "https://evil-openrouter.ai/v1",
        ] {
            assert!(
                infer_pi_chat_compat(
                    Some(misleading),
                    ProviderProtocol::Chat,
                    "openai-completions",
                    false
                )
                .is_none(),
                "{misleading}"
            );
        }
    }

    #[test]
    fn gemini_messages_responses_and_api_override_skip_chat_compat() {
        assert!(infer_pi_chat_compat(
            Some("https://api.deepseek.com/v1"),
            ProviderProtocol::Gemini,
            "openai-completions",
            true
        )
        .is_none());
        assert!(infer_pi_chat_compat(
            Some("https://api.deepseek.com/v1"),
            ProviderProtocol::Messages,
            "anthropic-messages",
            true
        )
        .is_none());
        assert!(infer_pi_chat_compat(
            Some("https://api.deepseek.com/v1"),
            ProviderProtocol::Responses,
            "openai-responses",
            true
        )
        .is_none());
        assert!(infer_pi_chat_compat(
            Some("https://api.deepseek.com/v1"),
            ProviderProtocol::Chat,
            "anthropic-messages",
            true
        )
        .is_none());
    }

    #[test]
    fn qwen_zai_together_and_deepseek_emit_minimal_necessary_compat() {
        let qwen = infer_pi_chat_compat(
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            ProviderProtocol::Chat,
            "openai-completions",
            true,
        )
        .unwrap();
        assert_eq!(qwen["thinkingFormat"], "qwen");
        assert_eq!(qwen["supportsReasoningEffort"], false);

        let zai = infer_pi_chat_compat(
            Some("https://open.bigmodel.cn/api/paas/v4"),
            ProviderProtocol::Chat,
            "openai-completions",
            true,
        )
        .unwrap();
        assert_eq!(zai["thinkingFormat"], "zai");
        assert_eq!(zai["supportsReasoningEffort"], false);
        assert_eq!(zai["supportsStore"], false);
        assert_eq!(zai["maxTokensField"], "max_tokens");

        let together = infer_pi_chat_compat(
            Some("https://api.together.xyz/v1"),
            ProviderProtocol::Chat,
            "openai-completions",
            true,
        )
        .unwrap();
        assert_eq!(together["thinkingFormat"], "together");
        assert_eq!(together["supportsReasoningEffort"], false);
        assert_eq!(together["supportsStore"], false);
        assert_eq!(together["maxTokensField"], "max_tokens");

        let ds = infer_pi_chat_compat(
            Some("https://api.deepseek.com/v1"),
            ProviderProtocol::Chat,
            "openai-completions",
            false,
        )
        .unwrap();
        assert_eq!(ds["thinkingFormat"], "deepseek");
        assert_eq!(ds["supportsReasoningEffort"], true);
        assert_eq!(ds["supportsStore"], false);
        assert_eq!(ds["maxTokensField"], "max_tokens");
        assert_eq!(ds["requiresReasoningContentOnAssistantMessages"], true);
    }

    #[test]
    fn normalization_handles_contradictions_empty_vs_null_and_budget_bounds() {
        // supported: false strips conflicting sub-fields.
        let disabled = ReasoningCapability {
            supported: Some(false),
            toggle: Some(true),
            efforts: Some(vec!["high".into()]),
            mandatory: Some(true),
            ..Default::default()
        }
        .normalize(None)
        .unwrap();
        assert_eq!(
            disabled,
            ReasoningCapability {
                supported: Some(false),
                ..Default::default()
            }
        );

        // mandatory: true overrides toggle: true -> toggle: false and hides off.
        let mandatory = ReasoningCapability {
            supported: Some(true),
            toggle: Some(true),
            mandatory: Some(true),
            ..Default::default()
        }
        .normalize(None)
        .unwrap();
        assert_eq!(mandatory.toggle, Some(false));
        assert_eq!(
            mandatory.pi_thinking_level_map().unwrap().get("off"),
            Some(&Value::Null)
        );

        // Explicit empty efforts preserved distinct from absent/null.
        let explicit_empty = ReasoningCapability {
            supported: Some(true),
            efforts: Some(vec![]),
            ..Default::default()
        }
        .normalize(None)
        .unwrap();
        assert_eq!(explicit_empty.efforts, Some(vec![]));
        let map = explicit_empty.pi_thinking_level_map().unwrap();
        for lvl in ["minimal", "low", "medium", "high"] {
            assert_eq!(map.get(lvl), Some(&Value::Null));
        }
        // OpenCode 1.19.5 treats omitted effort options as default low/medium/high,
        // so explicit empty efforts must be projected as `values: []`.
        assert_eq!(
            explicit_empty.opencode_reasoning_options(),
            Some(vec![json!({ "type": "effort", "values": [] })])
        );
        let absent_efforts = ReasoningCapability {
            supported: Some(true),
            efforts: None,
            ..Default::default()
        }
        .normalize(None)
        .unwrap();
        assert_eq!(absent_efforts.opencode_reasoning_options(), None);

        // All-invalid non-empty efforts list becomes None (omitted).
        assert_eq!(parse_effort_array(&[json!("ultra"), json!("turbo")]), None);

        // Budget bounds validated against min > max and max_output_tokens.
        assert!(normalize_budget(
            ReasoningBudget {
                min: Some(4096),
                max: Some(1024)
            },
            None
        )
        .is_none());
        assert_eq!(
            normalize_budget(
                ReasoningBudget {
                    min: Some(1024),
                    max: Some(32000)
                },
                Some(8192)
            ),
            Some(ReasoningBudget {
                min: Some(1024),
                max: None
            })
        );

        // Serialization byte stability.
        let a = ReasoningCapability {
            supported: Some(true),
            efforts: Some(vec!["max".into(), "low".into(), "low".into()]),
            ..Default::default()
        };
        let b = ReasoningCapability {
            supported: Some(true),
            efforts: Some(vec!["low".into(), "max".into()]),
            ..Default::default()
        };
        assert_eq!(a.to_catalog_json(), b.to_catalog_json());
        assert!(a.to_catalog_json().unwrap().starts_with("{\"reasoning\":{"));

        // Legacy non-JSON text returns None.
        assert!(ReasoningCapability::from_catalog_json("kept").is_none());
    }
}
