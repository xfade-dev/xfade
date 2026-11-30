use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model_alias::Tier;
use crate::models::{Provider, ToolKind};

/// How a template rule's upstream model was determined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchSource {
    ProbeExact,
    ProbeTier,
    Fallback,
    Unmatched,
}

/// Mode for applying a template or switching a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    #[default]
    Replace,
    Merge,
}

/// Single alias rule inside a [`ModelMapTemplate`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemplateAliasRule {
    pub client_alias: String,
    pub tier: Tier,
    #[serde(default)]
    pub preferred_patterns: Vec<String>,
    #[serde(default)]
    pub vendor_fallbacks: BTreeMap<String, String>,
}

/// Built-in or user-defined model mapping template.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelMapTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub client_tool: Option<ToolKind>,
    pub rules: Vec<TemplateAliasRule>,
}

/// Result of resolving a [`ModelMapTemplate`] against a target provider and optional
/// `/v1/models` probe catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedTemplateRule {
    pub client_alias: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub tier: Tier,
    pub match_source: MatchSource,
}

fn fallbacks(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn rule(
    client_alias: &str,
    tier: Tier,
    preferred: &[&str],
    vendor_pairs: &[(&str, &str)],
) -> TemplateAliasRule {
    TemplateAliasRule {
        client_alias: client_alias.to_string(),
        tier,
        preferred_patterns: preferred.iter().map(|s| (*s).to_string()).collect(),
        vendor_fallbacks: fallbacks(vendor_pairs),
    }
}

/// Built-in templates shipped with `xfade`, merged with optional user-defined
/// custom templates from `$XFADE_CONFIG_DIR/xfade/model_map_templates.json`
/// (or `~/.config/xfade/model_map_templates.json`).
///
/// Built-in template IDs always come from the current binary so stale snapshots
/// on disk never shadow upgraded built-in defaults.
pub fn all_templates() -> Vec<ModelMapTemplate> {
    let paths = crate::paths::AppPaths::from_env();
    let path = resolve_existing_templates_path(
        &paths.model_map_templates_path(),
        paths.legacy_platform_templates_path().as_deref(),
    );
    all_templates_from_path(Some(&path))
}

pub fn all_templates_from_path(custom_path: Option<&std::path::Path>) -> Vec<ModelMapTemplate> {
    let mut templates = builtin_templates();
    if let Some(custom) = custom_path.and_then(load_custom_templates_from) {
        for t in custom {
            if !templates.iter().any(|existing| existing.id == t.id) {
                templates.push(t);
            }
        }
    }
    templates
}

pub fn find_template(id: &str) -> Option<ModelMapTemplate> {
    let needle = id.trim();
    all_templates().into_iter().find(|t| t.id == needle)
}

/// Look up a built-in template without reading any user config files on disk.
pub fn find_builtin_template(id: &str) -> Option<ModelMapTemplate> {
    let needle = id.trim();
    builtin_templates().into_iter().find(|t| t.id == needle)
}

pub fn builtin_templates() -> Vec<ModelMapTemplate> {
    let haiku_vendors: &[(&str, &str)] = &[
        ("anthropic", "claude-haiku-5-5"),
        ("openrouter", "anthropic/claude-haiku-5-5"),
        ("deepseek", "deepseek-v4.1-flash"),
        ("glm", "glm-5.3-flash"),
        ("kimi", "kimi-k2.5"),
        ("openai", "gpt-6-luna"),
        ("gemini", "gemini-4-carbon"),
        ("qwen", "qwen3.8-flash"),
        ("minimax", "MiniMax-M3.1-Flash"),
    ];

    vec![
        ModelMapTemplate {
            id: "claude-code-standard".into(),
            name: "Claude Code Standard".into(),
            description: "Map Opus/Sonnet/Haiku family aliases to matched upstream models".into(),
            client_tool: Some(ToolKind::ClaudeCode),
            rules: vec![
                rule(
                    "opus",
                    Tier::Flagship,
                    &[
                        "claude-opus-5-5",
                        "claude-opus-5.5",
                        "claude-opus-5",
                        "claude-opus-4",
                        "claude-opus",
                    ],
                    &[
                        ("anthropic", "claude-opus-5-5"),
                        ("openrouter", "anthropic/claude-opus-5-5"),
                    ],
                ),
                rule(
                    "sonnet",
                    Tier::Balanced,
                    &[
                        "claude-sonnet-5-5",
                        "claude-sonnet-5.5",
                        "claude-sonnet-5",
                        "claude-sonnet-4",
                        "claude-3-7-sonnet",
                        "claude-sonnet",
                    ],
                    &[
                        ("anthropic", "claude-sonnet-5-5"),
                        ("openrouter", "anthropic/claude-sonnet-5-5"),
                    ],
                ),
                rule(
                    "haiku",
                    Tier::Fast,
                    &[
                        "claude-haiku-5-5",
                        "claude-haiku-5.5",
                        "claude-haiku-5",
                        "claude-haiku-4-5",
                        "claude-3-5-haiku",
                        "claude-haiku",
                    ],
                    &[
                        ("anthropic", "claude-haiku-5-5"),
                        ("openrouter", "anthropic/claude-haiku-5-5"),
                    ],
                ),
            ],
        },
        ModelMapTemplate {
            id: "codex-standard".into(),
            name: "Codex / Responses Standard".into(),
            description:
                "Map OpenAI/Codex model aliases (gpt-5, gpt-5-mini, o3, o4-mini) to latest models"
                    .into(),
            client_tool: Some(ToolKind::Codex),
            rules: vec![
                rule(
                    "o3",
                    Tier::Flagship,
                    &["gpt-6.2-astra", "o3-pro", "o3"],
                    &[
                        ("openai", "gpt-6.2-astra"),
                        ("openrouter", "openai/gpt-6.2-astra"),
                    ],
                ),
                rule(
                    "gpt-5",
                    Tier::Balanced,
                    &["gpt-6.2-sol", "gpt-6.1-terra", "gpt-5", "gpt-4.1", "gpt-4o"],
                    &[
                        ("openai", "gpt-6.2-sol"),
                        ("openrouter", "openai/gpt-6.2-sol"),
                    ],
                ),
                rule(
                    "gpt-5-mini",
                    Tier::Fast,
                    &["gpt-6-luna", "gpt-5-mini", "gpt-4.1-mini", "gpt-4o-mini"],
                    &[
                        ("openai", "gpt-6-luna"),
                        ("openrouter", "openai/gpt-6-luna"),
                    ],
                ),
                rule(
                    "o4-mini",
                    Tier::Fast,
                    &["gpt-6-luna", "o4-mini", "o3-mini"],
                    &[
                        ("openai", "gpt-6-luna"),
                        ("openrouter", "openai/gpt-6-luna"),
                    ],
                ),
            ],
        },
        ModelMapTemplate {
            id: "agy-gemini".into(),
            name: "Antigravity / Gemini".into(),
            description: "Map Gemini Pro/Flash & auxiliary title-gen aliases".into(),
            client_tool: Some(ToolKind::Agy),
            rules: vec![
                rule(
                    "gemini-2.5-pro",
                    Tier::Flagship,
                    &["gemini-4-neon", "gemini-3", "gemini-2.5-pro", "gemini-pro"],
                    &[
                        ("gemini", "gemini-4-neon"),
                        ("openrouter", "google/gemini-4-neon"),
                    ],
                ),
                rule(
                    "gemini-2.5-flash",
                    Tier::Fast,
                    &[
                        "gemini-4-hydrogen",
                        "gemini-4-carbon",
                        "gemini-3.8-flash",
                        "gemini-2.5-flash",
                        "gemini-flash",
                    ],
                    &[
                        ("gemini", "gemini-4-hydrogen"),
                        ("openrouter", "google/gemini-4-hydrogen"),
                    ],
                ),
                rule(
                    "gemini-3.1-flash-lite-preview",
                    Tier::Aux,
                    &[
                        "gemini-4-carbon",
                        "gemini-3.8-flash",
                        "gemini-2.5-flash-lite",
                        "gemini-2.5-flash",
                    ],
                    &[
                        ("gemini", "gemini-4-carbon"),
                        ("openrouter", "google/gemini-4-carbon"),
                    ],
                ),
            ],
        },
        ModelMapTemplate {
            id: "cost-saver".into(),
            name: "Cost Saver (All Fast/Balanced)".into(),
            description:
                "Route flagship & standard client aliases to fast/low-cost upstream models".into(),
            client_tool: None,
            rules: vec![
                rule(
                    "claude-opus-4",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "opus",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "claude-sonnet-4",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "sonnet",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "claude-haiku-4-5",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "haiku",
                    Tier::Fast,
                    &[
                        "claude-haiku-5.5",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-6-luna",
                        "claude-haiku",
                        "deepseek-chat",
                        "glm-4.5-air",
                        "gpt-5-mini",
                    ],
                    haiku_vendors,
                ),
                rule(
                    "gpt-5",
                    Tier::Fast,
                    &[
                        "gpt-6-luna",
                        "deepseek-v4.1-flash",
                        "glm-5.3-flash",
                        "gpt-5-mini",
                        "deepseek-chat",
                        "glm-4.5-air",
                    ],
                    haiku_vendors,
                ),
            ],
        },
    ]
}

fn custom_templates_path() -> Option<PathBuf> {
    Some(crate::paths::AppPaths::from_env().model_map_templates_path())
}

fn resolve_existing_templates_path(
    primary: &std::path::Path,
    legacy: Option<&std::path::Path>,
) -> PathBuf {
    if primary.exists() {
        return primary.to_path_buf();
    }
    if let Some(legacy_path) = legacy {
        if legacy_path.exists() {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                eprintln!(
                    "[xfade] warning: loading custom model_map_templates.json from legacy path {}; new writes go to {}",
                    legacy_path.display(),
                    primary.display()
                );
            });
            return legacy_path.to_path_buf();
        }
    }
    primary.to_path_buf()
}

fn load_custom_templates_from(path: &std::path::Path) -> Option<Vec<ModelMapTemplate>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<ModelMapTemplate>>(&raw).ok()
}

/// Infer a canonical vendor key from provider id and optional base_url.
pub fn infer_vendor_key(provider_id: &str, base_url: Option<&str>) -> Option<&'static str> {
    let hay = format!(
        "{} {}",
        provider_id.to_ascii_lowercase(),
        base_url.unwrap_or("").to_ascii_lowercase()
    );
    if hay.contains("openrouter") {
        Some("openrouter")
    } else if hay.contains("deepseek") {
        Some("deepseek")
    } else if hay.contains("glm") || hay.contains("bigmodel") || hay.contains("zhipu") {
        Some("glm")
    } else if hay.contains("kimi") || hay.contains("moonshot") {
        Some("kimi")
    } else if hay.contains("qwen")
        || hay.contains("qianwen")
        || hay.contains("dashscope")
        || hay.contains("tongyi")
    {
        Some("qwen")
    } else if hay.contains("minimax") {
        Some("minimax")
    } else if hay.contains("anthropic") || hay.contains("claude") {
        Some("anthropic")
    } else if hay.contains("gemini") || hay.contains("generativelanguage") || hay.contains("google")
    {
        Some("gemini")
    } else if hay.contains("openai") || hay.contains("codex") {
        Some("openai")
    } else {
        None
    }
}

/// Extract `(semantic_version_parts, date_or_build_tag)` from a model ID so
/// newer generations (e.g. `claude-sonnet-5.5`, `gpt-6.2-astra`) sort ahead of
/// older ones (`claude-sonnet-4`, `gpt-5`) regardless of string length.
///
/// Numbers >= 1000 (e.g. `20250514`, `2512`) or 4-digit zero-padded tags (e.g. `0711`)
/// are treated as date/build tags rather than major versions.
fn extract_version_key(model_id: &str) -> (Vec<u32>, u32) {
    let tail = model_id.rsplit('/').next().unwrap_or(model_id);
    let mut semver = Vec::new();
    let mut date_tag: u32 = 0;

    for token in tail.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        if token.is_empty() {
            continue;
        }
        let Some(digit_pos) = token.find(|c: char| c.is_ascii_digit()) else {
            continue;
        };
        // Take the numeric/dotted prefix starting at the first digit (e.g. "4o" -> "4", "v4.1" -> "4.1")
        let slice = &token[digit_pos..];
        let num_end = slice
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(slice.len());
        let num_str = slice[..num_end].trim_end_matches('.');
        if num_str.is_empty() {
            continue;
        }
        for part in num_str.split('.') {
            if part.is_empty() {
                continue;
            }
            if let Ok(n) = part.parse::<u32>() {
                if n >= 1000 || (part.len() == 4 && part.starts_with('0')) {
                    date_tag = date_tag.max(n);
                } else {
                    semver.push(n);
                }
            }
        }
    }
    (semver, date_tag)
}

fn is_better_candidate(
    new_primary: usize,
    new_cand: &str,
    cur_primary: usize,
    cur_cand: &str,
) -> bool {
    if new_primary != cur_primary {
        return new_primary < cur_primary;
    }
    let (new_ver, new_date) = extract_version_key(new_cand);
    let (cur_ver, cur_date) = extract_version_key(cur_cand);
    match new_ver.cmp(&cur_ver) {
        std::cmp::Ordering::Greater => return true,
        std::cmp::Ordering::Less => return false,
        std::cmp::Ordering::Equal => {}
    }
    match new_date.cmp(&cur_date) {
        std::cmp::Ordering::Greater => return true,
        std::cmp::Ordering::Less => return false,
        std::cmp::Ordering::Equal => {}
    }
    new_cand.len() < cur_cand.len()
}

fn model_vendor(model: &str) -> Option<&'static str> {
    let bare = model
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    if bare.starts_with("claude") {
        Some("anthropic")
    } else if bare.starts_with("gpt")
        || bare.starts_with("o1")
        || bare.starts_with("o3")
        || bare.starts_with("o4")
        || bare.starts_with("chatgpt")
        || bare.starts_with("codex")
    {
        Some("openai")
    } else if bare.starts_with("gemini") {
        Some("gemini")
    } else if bare.starts_with("deepseek") {
        Some("deepseek")
    } else if bare.starts_with("glm") {
        Some("glm")
    } else if bare.starts_with("kimi") {
        Some("kimi")
    } else if bare.starts_with("qwen") {
        Some("qwen")
    } else if bare.starts_with("minimax") {
        Some("minimax")
    } else {
        None
    }
}

fn template_primary_vendor(template_id: &str) -> Option<&'static str> {
    match template_id {
        "codex-standard" => Some("openai"),
        "agy-gemini" => Some("gemini"),
        "cost-saver" => None,
        _ => Some("anthropic"),
    }
}

fn is_vendor_allowed(cand: &str, expected_vendor: Option<&str>) -> bool {
    match expected_vendor {
        None => true,
        Some(expected) => model_vendor(cand) == Some(expected),
    }
}

fn is_cross_tier_downgrade(cand: &str, expected_tier: Tier) -> bool {
    crate::model_alias::normalize_model("*", cand)
        .inferred_tier
        .is_some_and(|cand_tier| cand_tier > expected_tier)
}

fn match_preferred_in_catalog(
    patterns: &[String],
    catalog: &[String],
    expected_tier: Tier,
    allow_downgrade: bool,
    expected_vendor: Option<&str>,
) -> Option<String> {
    if catalog.is_empty() || patterns.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &str)> = None;
    for pat in patterns {
        let p = pat.to_ascii_lowercase();
        for cand in catalog {
            if !is_vendor_allowed(cand, expected_vendor) {
                continue;
            }
            if !allow_downgrade && is_cross_tier_downgrade(cand, expected_tier) {
                continue;
            }
            let c = cand.to_ascii_lowercase();
            let tail = c.rsplit('/').next().unwrap_or(&c);
            let score = if c == p {
                Some(0usize)
            } else if tail == p {
                Some(1usize)
            } else if tail.starts_with(&p) {
                Some(2usize)
            } else if c.contains(&p) {
                Some(3usize)
            } else {
                None
            };
            if let Some(rank) = score {
                if best.is_none_or(|(b_rank, b_cand)| {
                    is_better_candidate(rank, cand.as_str(), b_rank, b_cand)
                }) {
                    best = Some((rank, cand.as_str()));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, s)| s.to_string())
}

fn match_tier_in_catalog(
    tier: Tier,
    catalog: &[String],
    allow_downgrade: bool,
    expected_vendor: Option<&str>,
) -> Option<String> {
    if catalog.is_empty() {
        return None;
    }
    let is_light = |c: &str| {
        c.contains("mini")
            || c.contains("lite")
            || c.contains("air")
            || c.contains("nano")
            || c.contains("haiku")
            || c.contains("flash")
            || c.contains("luna")
            || c.contains("carbon")
    };
    let keywords: &[&str] = match tier {
        Tier::Flagship => &[
            "opus",
            "astra",
            "neon",
            "v4-pro",
            "qwen3.8-max",
            "qwen3.7-max",
            "qwen-max",
            "minimax-m3",
            "reasoner",
            "r1",
            "o3",
            "pro",
            "max",
            "thinking",
        ],
        Tier::Balanced => &[
            "sonnet",
            "sol",
            "terra",
            "hydrogen",
            "qwen-plus",
            "qwen3.7-plus",
            "minimax-m2.7",
            "chat",
            "v3",
            "plus",
            "k2.5",
            "k2",
            "gpt-6",
            "gpt-5",
            "gpt-4o",
            "5.3",
            "4.5",
        ],
        Tier::Fast | Tier::Aux => &[
            "haiku",
            "luna",
            "carbon",
            "qwen3.8-flash",
            "qwen-flash",
            "minimax-m3.1-flash",
            "minimax-m2.5",
            "flash-lite",
            "flash",
            "mini",
            "lite",
            "air",
            "nano",
            "turbo",
        ],
    };

    let mut best: Option<(usize, &str)> = None;
    for (kw_idx, kw) in keywords.iter().enumerate() {
        for cand in catalog {
            if !is_vendor_allowed(cand, expected_vendor) {
                continue;
            }
            if !allow_downgrade && is_cross_tier_downgrade(cand, tier) {
                continue;
            }
            let c = cand.to_ascii_lowercase();
            if !c.contains(kw) {
                continue;
            }
            if matches!(tier, Tier::Flagship) && is_light(&c) {
                continue;
            }
            // For Balanced, prefer non-light models over light models when both match
            let penalty = if matches!(tier, Tier::Balanced) && is_light(&c) {
                keywords.len()
            } else {
                0
            };
            let primary = kw_idx + penalty;
            if best.is_none_or(|(b_pri, b_cand)| {
                is_better_candidate(primary, cand.as_str(), b_pri, b_cand)
            }) {
                best = Some((primary, cand.as_str()));
            }
        }
    }
    best.map(|(_, s)| s.to_string())
}

/// Resolve every rule in `template` for `provider_id` using discovered upstream models
/// first, then vendor fallbacks.
pub fn resolve_template_for_provider(
    template: &ModelMapTemplate,
    provider_id: &str,
    provider_base_url: Option<&str>,
    discovered_models: &[String],
) -> Vec<ResolvedTemplateRule> {
    let vendor = infer_vendor_key(provider_id, provider_base_url);
    let allow_downgrade = template.id == "cost-saver";
    let expected_vendor = template_primary_vendor(&template.id);
    template
        .rules
        .iter()
        .map(|r| {
            if let Some(m) = match_preferred_in_catalog(
                &r.preferred_patterns,
                discovered_models,
                r.tier,
                allow_downgrade,
                expected_vendor,
            ) {
                ResolvedTemplateRule {
                    client_alias: r.client_alias.clone(),
                    provider_id: provider_id.to_string(),
                    upstream_model: m,
                    tier: r.tier,
                    match_source: MatchSource::ProbeExact,
                }
            } else if let Some(m) =
                match_tier_in_catalog(r.tier, discovered_models, allow_downgrade, expected_vendor)
            {
                ResolvedTemplateRule {
                    client_alias: r.client_alias.clone(),
                    provider_id: provider_id.to_string(),
                    upstream_model: m,
                    tier: r.tier,
                    match_source: MatchSource::ProbeTier,
                }
            } else if let Some(m) = vendor
                .and_then(|v| r.vendor_fallbacks.get(v))
                .filter(|m| is_vendor_allowed(m, expected_vendor))
            {
                ResolvedTemplateRule {
                    client_alias: r.client_alias.clone(),
                    provider_id: provider_id.to_string(),
                    upstream_model: m.clone(),
                    tier: r.tier,
                    match_source: MatchSource::Fallback,
                }
            } else {
                ResolvedTemplateRule {
                    client_alias: r.client_alias.clone(),
                    provider_id: provider_id.to_string(),
                    upstream_model: String::new(),
                    tier: r.tier,
                    match_source: MatchSource::Unmatched,
                }
            }
        })
        .collect()
}

/// Convenience helper when resolving against a registered [`Provider`].
pub fn resolve_template_with_provider(
    template: &ModelMapTemplate,
    provider: Option<&Provider>,
    provider_id: &str,
    discovered_models: &[String],
) -> Vec<ResolvedTemplateRule> {
    let base_url = provider.and_then(|p| p.base_url.as_deref());
    resolve_template_for_provider(template, provider_id, base_url, discovered_models)
}

/// Source format detected when synchronizing model map templates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSyncSource {
    OpenRouterCatalog,
    RemoteManifest,
}

/// Summary returned by [`sync_model_map_templates`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemplateSyncResult {
    pub source_url: String,
    pub source_kind: TemplateSyncSource,
    pub templates_updated: usize,
    pub models_inspected: usize,
    pub output_path: String,
    pub templates: Vec<ModelMapTemplate>,
}

/// Public path to `~/.config/xfade/model_map_templates.json`.
pub fn model_map_templates_path() -> Option<PathBuf> {
    custom_templates_path()
}

/// Remove the synced/custom `~/.config/xfade/model_map_templates.json` file (and any
/// legacy platform-path copy) if it exists.
pub fn reset_custom_templates() -> crate::error::Result<bool> {
    let paths = crate::paths::AppPaths::from_env();
    let mut removed = false;
    let primary = paths.model_map_templates_path();
    if primary.exists() {
        std::fs::remove_file(&primary)?;
        removed = true;
    }
    if let Some(legacy) = paths.legacy_platform_templates_path() {
        if legacy.exists() {
            std::fs::remove_file(&legacy)?;
            removed = true;
        }
    }
    Ok(removed)
}

fn save_custom_templates(templates: &[ModelMapTemplate]) -> crate::error::Result<PathBuf> {
    let path = custom_templates_path().ok_or_else(|| crate::error::CoreError::ConfigParse {
        path: "model_map_templates.json".into(),
        msg: "could not determine user config directory".to_string(),
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(templates)?;
    std::fs::write(&path, json)?;
    Ok(path)
}

#[derive(Debug, Clone)]
struct OpenRouterCatalogEntry {
    full_id: String,
    bare_id: String,
    vendor: &'static str,
    created: i64,
    prompt_price: f64,
}

fn canonical_openrouter_vendor(namespace: &str) -> Option<&'static str> {
    match namespace.trim().to_ascii_lowercase().as_str() {
        "anthropic" => Some("anthropic"),
        "openai" => Some("openai"),
        "google" => Some("gemini"),
        "deepseek" => Some("deepseek"),
        "z-ai" | "zhipu" | "glm" => Some("glm"),
        "moonshotai" | "moonshot" | "kimi" => Some("kimi"),
        "qwen" => Some("qwen"),
        "minimax" => Some("minimax"),
        _ => None,
    }
}

fn parse_price_f64(val: Option<&serde_json::Value>) -> f64 {
    let Some(v) = val else { return 0.0 };
    let n = match v {
        serde_json::Value::Number(num) => num.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => s.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    };
    if n.is_finite() && n > 0.0 {
        n
    } else {
        0.0
    }
}

fn is_variant_suffix(id: &str) -> bool {
    id.contains(':')
        || id.ends_with("-free")
        || id.contains("guard")
        || id.contains("embed")
        || id.contains("tts")
        || id.contains("whisper")
        || id.contains("dall-e")
        || id.contains("image")
        || id.contains("audio")
        || id.contains("realtime")
        || id.contains("moderation")
}

fn pick_best_vendor_model<'a>(
    entries: &[&'a OpenRouterCatalogEntry],
    tier: Tier,
) -> Option<&'a OpenRouterCatalogEntry> {
    if entries.is_empty() {
        return None;
    }
    let bare_ids: Vec<String> = entries.iter().map(|e| e.bare_id.clone()).collect();
    if let Some(matched_bare) = match_tier_in_catalog(tier, &bare_ids, false, None) {
        return entries
            .iter()
            .copied()
            .filter(|e| e.bare_id == matched_bare)
            .max_by_key(|e| e.created);
    }

    // Fallback when no tier keyword matches: sort by price direction + created + version
    match tier {
        Tier::Flagship => entries.iter().copied().max_by(|a, b| {
            a.created
                .cmp(&b.created)
                .then_with(|| extract_version_key(&a.bare_id).cmp(&extract_version_key(&b.bare_id)))
                .then_with(|| {
                    a.prompt_price
                        .partial_cmp(&b.prompt_price)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }),
        Tier::Balanced => entries.iter().copied().max_by(|a, b| {
            a.created
                .cmp(&b.created)
                .then_with(|| extract_version_key(&a.bare_id).cmp(&extract_version_key(&b.bare_id)))
        }),
        Tier::Fast | Tier::Aux => entries.iter().copied().min_by(|a, b| {
            a.prompt_price
                .partial_cmp(&b.prompt_price)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.created.cmp(&a.created))
        }),
    }
}

fn prepend_unique(patterns: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }
    if !patterns.iter().any(|p| p.eq_ignore_ascii_case(trimmed)) {
        patterns.insert(0, trimmed.to_string());
    }
}

/// Derive updated [`ModelMapTemplate`]s from an OpenRouter `/api/v1/models` JSON payload.
pub fn derive_templates_from_openrouter_bytes(
    bytes: &[u8],
) -> crate::error::Result<(Vec<ModelMapTemplate>, usize)> {
    let root: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| {
        crate::error::CoreError::Proxy(format!("failed to parse OpenRouter catalog JSON: {e}"))
    })?;
    let items = root.get("data").and_then(|d| d.as_array()).ok_or_else(|| {
        crate::error::CoreError::Proxy(
            "OpenRouter catalog JSON missing expected 'data' array".to_string(),
        )
    })?;

    let mut entries = Vec::new();
    for item in items {
        let Some(raw_id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let full_id = raw_id.trim().to_string();
        if full_id.is_empty() || is_variant_suffix(&full_id) {
            continue;
        }
        let Some((ns, bare)) = full_id.split_once('/') else {
            continue;
        };
        let Some(vendor) = canonical_openrouter_vendor(ns) else {
            continue;
        };
        let created = item.get("created").and_then(|v| v.as_i64()).unwrap_or(0);
        let prompt_price = parse_price_f64(item.get("pricing").and_then(|p| p.get("prompt")));
        entries.push(OpenRouterCatalogEntry {
            full_id: full_id.clone(),
            bare_id: bare.to_string(),
            vendor,
            created,
            prompt_price,
        });
    }

    let inspected = items.len();
    let mut by_vendor: BTreeMap<&'static str, Vec<&OpenRouterCatalogEntry>> = BTreeMap::new();
    for e in &entries {
        by_vendor.entry(e.vendor).or_default().push(e);
    }

    let vendors = [
        "anthropic",
        "openai",
        "gemini",
        "deepseek",
        "glm",
        "kimi",
        "qwen",
        "minimax",
    ];
    let tiers = [Tier::Flagship, Tier::Balanced, Tier::Fast, Tier::Aux];

    let mut best_map: BTreeMap<(&'static str, &'static str), &OpenRouterCatalogEntry> =
        BTreeMap::new();
    for vendor in vendors {
        if let Some(list) = by_vendor.get(vendor) {
            for tier in tiers {
                if let Some(best) = pick_best_vendor_model(list, tier) {
                    best_map.insert((vendor, tier.as_str()), best);
                }
            }
        }
    }

    let mut templates = builtin_templates();
    for tpl in &mut templates {
        let primary_vendor = template_primary_vendor(&tpl.id).unwrap_or("anthropic");
        for rule in &mut tpl.rules {
            let tier_label = rule.tier.as_str();
            for vendor in vendors {
                if let Some(best) = best_map.get(&(vendor, tier_label)) {
                    rule.vendor_fallbacks
                        .insert(vendor.to_string(), best.bare_id.clone());
                    if vendor == primary_vendor {
                        prepend_unique(&mut rule.preferred_patterns, &best.bare_id);
                    }
                }
            }
            if let Some(best_or) = best_map.get(&(primary_vendor, tier_label)) {
                rule.vendor_fallbacks
                    .insert("openrouter".to_string(), best_or.full_id.clone());
            }
        }
    }

    Ok((templates, inspected))
}

/// Parse either a remote `Vec<ModelMapTemplate>` manifest or an OpenRouter `/api/v1/models` payload.
pub fn parse_synced_templates_payload(
    bytes: &[u8],
) -> crate::error::Result<(TemplateSyncSource, Vec<ModelMapTemplate>, usize)> {
    let root: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| {
        crate::error::CoreError::Proxy(format!("failed to parse template sync JSON: {e}"))
    })?;

    if root.is_array() {
        let remote: Vec<ModelMapTemplate> = serde_json::from_value(root).map_err(|e| {
            crate::error::CoreError::Proxy(format!("invalid remote template manifest: {e}"))
        })?;
        let mut templates = builtin_templates();
        for t in remote {
            if let Some(pos) = templates.iter().position(|existing| existing.id == t.id) {
                templates[pos] = t;
            } else {
                templates.push(t);
            }
        }
        return Ok((TemplateSyncSource::RemoteManifest, templates, 0));
    }

    let (templates, inspected) = derive_templates_from_openrouter_bytes(bytes)?;
    Ok((TemplateSyncSource::OpenRouterCatalog, templates, inspected))
}

/// Fetch either an OpenRouter-compatible model catalog or a remote `model_map_templates.json`
/// manifest, derive/merge templates, and write them to `~/.config/xfade/model_map_templates.json`
/// unless `dry_run` is true.
pub async fn sync_model_map_templates(
    url: Option<&str>,
    dry_run: bool,
) -> crate::error::Result<TemplateSyncResult> {
    let target_url = url.unwrap_or(crate::proxy::DEFAULT_OPENROUTER_MODELS_URL);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| {
            crate::error::CoreError::Proxy(format!("failed to initialize HTTP client: {e}"))
        })?;

    let res = client
        .get(target_url)
        .header("User-Agent", "xfade-sync/1.0")
        .send()
        .await
        .map_err(|e| {
            crate::error::CoreError::Proxy(format!(
                "failed to fetch model map sync source from {target_url}: {e}"
            ))
        })?;

    let status = res.status();
    if !status.is_success() {
        return Err(crate::error::CoreError::Proxy(format!(
            "model map sync request to {target_url} returned HTTP {status}"
        )));
    }

    if let Some(content_length) = res.content_length() {
        const MAX_BODY_BYTES: u64 = 25 * 1024 * 1024;
        if content_length > MAX_BODY_BYTES {
            return Err(crate::error::CoreError::Proxy(format!(
                "sync response from {target_url} exceeds 25MB limit ({content_length} bytes)"
            )));
        }
    }

    let bytes = res.bytes().await.map_err(|e| {
        crate::error::CoreError::Proxy(format!(
            "failed to read response bytes from {target_url}: {e}"
        ))
    })?;

    let (source_kind, templates, models_inspected) = parse_synced_templates_payload(&bytes)?;
    let output_path = if dry_run {
        custom_templates_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/.config/xfade/model_map_templates.json".to_string())
    } else {
        save_custom_templates(&templates)?.display().to_string()
    };

    Ok(TemplateSyncResult {
        source_url: target_url.to_string(),
        source_kind,
        templates_updated: templates.len(),
        models_inspected,
        output_path,
        templates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_template_prefers_probe_exact_over_tier_and_fallback() {
        let tpl = find_builtin_template("claude-code-standard").unwrap();
        let catalog = vec![
            "anthropic/claude-opus-4".to_string(),
            "anthropic/claude-sonnet-4".to_string(),
            "anthropic/claude-haiku-4-5".to_string(),
        ];
        let resolved = resolve_template_for_provider(
            &tpl,
            "openrouter",
            Some("https://openrouter.ai/api/v1"),
            &catalog,
        );
        assert_eq!(resolved.len(), 3);
        let sonnet = resolved
            .iter()
            .find(|r| r.client_alias == "sonnet")
            .unwrap();
        assert_eq!(sonnet.upstream_model, "anthropic/claude-sonnet-4");
        assert_eq!(sonnet.match_source, MatchSource::ProbeExact);
    }

    #[test]
    fn resolve_template_uses_probe_tier_for_heterogeneous_catalog() {
        let saver = find_builtin_template("cost-saver").unwrap();
        let catalog = vec![
            "deepseek-turbo".to_string(),
            "deepseek-reasoner".to_string(),
        ];
        let resolved =
            resolve_template_for_provider(&saver, "ds", Some("https://api.deepseek.com"), &catalog);
        let sonnet = resolved
            .iter()
            .find(|r| r.client_alias == "sonnet")
            .unwrap();
        assert_eq!(sonnet.upstream_model, "deepseek-turbo");
        assert_eq!(sonnet.match_source, MatchSource::ProbeTier);

        // `claude-code-standard` is vendor-locked to anthropic and must not resolve to deepseek.
        let std_tpl = find_builtin_template("claude-code-standard").unwrap();
        let std_resolved = resolve_template_for_provider(
            &std_tpl,
            "ds",
            Some("https://api.deepseek.com"),
            &catalog,
        );
        assert!(std_resolved
            .iter()
            .all(|r| r.match_source == MatchSource::Unmatched));
    }

    #[test]
    fn resolve_template_falls_back_when_catalog_empty() {
        let std_tpl = find_builtin_template("claude-code-standard").unwrap();
        let ant_resolved = resolve_template_for_provider(
            &std_tpl,
            "anthropic",
            Some("https://api.anthropic.com"),
            &[],
        );
        let haiku = ant_resolved
            .iter()
            .find(|r| r.client_alias == "haiku")
            .unwrap();
        assert_eq!(haiku.upstream_model, "claude-haiku-5-5");
        assert_eq!(haiku.match_source, MatchSource::Fallback);

        let saver = find_builtin_template("cost-saver").unwrap();
        let glm_resolved = resolve_template_for_provider(
            &saver,
            "glm",
            Some("https://open.bigmodel.cn/api/anthropic"),
            &[],
        );
        let saver_haiku = glm_resolved
            .iter()
            .find(|r| r.client_alias == "haiku")
            .unwrap();
        assert_eq!(saver_haiku.upstream_model, "glm-5.3-flash");
        assert_eq!(saver_haiku.match_source, MatchSource::Fallback);
    }

    #[test]
    fn match_tier_prefers_newer_version_over_shorter_older_name() {
        let catalog = vec![
            "claude-sonnet-4".to_string(),
            "claude-sonnet-5.5".to_string(),
            "claude-opus-4-1".to_string(),
            "claude-opus-5.5".to_string(),
            "claude-haiku-4-5".to_string(),
            "claude-haiku-5.5".to_string(),
        ];
        assert_eq!(
            match_tier_in_catalog(Tier::Flagship, &catalog, false, None).as_deref(),
            Some("claude-opus-5.5")
        );
        assert_eq!(
            match_tier_in_catalog(Tier::Balanced, &catalog, false, None).as_deref(),
            Some("claude-sonnet-5.5")
        );
        assert_eq!(
            match_tier_in_catalog(Tier::Fast, &catalog, false, None).as_deref(),
            Some("claude-haiku-5.5")
        );
    }

    #[test]
    fn match_preferred_prefers_newer_version_when_same_rank() {
        let patterns = vec!["claude-sonnet".to_string()];
        let catalog = vec![
            "claude-sonnet-4".to_string(),
            "claude-sonnet-4-5-20250929".to_string(),
            "claude-sonnet-5.5".to_string(),
        ];
        assert_eq!(
            match_preferred_in_catalog(&patterns, &catalog, Tier::Balanced, false, None).as_deref(),
            Some("claude-sonnet-5.5")
        );
    }

    #[test]
    fn derive_templates_from_openrouter_updates_fallbacks_and_preferred() {
        let payload = serde_json::json!({
            "data": [
                {
                    "id": "anthropic/claude-opus-6.0",
                    "created": 1790000000,
                    "pricing": { "prompt": "0.000005" }
                },
                {
                    "id": "anthropic/claude-sonnet-6.0",
                    "created": 1790000000,
                    "pricing": { "prompt": "0.000002" }
                },
                {
                    "id": "anthropic/claude-haiku-6.0",
                    "created": 1790000000,
                    "pricing": { "prompt": "0.0000001" }
                },
                {
                    "id": "deepseek/deepseek-v5-pro",
                    "created": 1790000000,
                    "pricing": { "prompt": "0.000001" }
                },
                {
                    "id": "anthropic/claude-opus-6.0:free",
                    "created": 1790000001,
                    "pricing": { "prompt": "0" }
                }
            ]
        });
        let (kind, templates, inspected) =
            parse_synced_templates_payload(payload.to_string().as_bytes()).unwrap();
        assert_eq!(kind, TemplateSyncSource::OpenRouterCatalog);
        assert_eq!(inspected, 5);
        let cc = templates
            .iter()
            .find(|t| t.id == "claude-code-standard")
            .unwrap();
        let opus = cc.rules.iter().find(|r| r.client_alias == "opus").unwrap();
        assert_eq!(
            opus.vendor_fallbacks.get("anthropic").map(String::as_str),
            Some("claude-opus-6.0")
        );
        assert_eq!(
            opus.vendor_fallbacks.get("openrouter").map(String::as_str),
            Some("anthropic/claude-opus-6.0")
        );
        assert_eq!(
            opus.preferred_patterns.first().map(String::as_str),
            Some("claude-opus-6.0")
        );
    }

    #[test]
    fn parse_synced_templates_supports_remote_manifest_array() {
        let manifest = serde_json::json!([
            {
                "id": "custom-team-template",
                "name": "Custom Team",
                "description": "Synced from remote manifest",
                "client_tool": "claude-code",
                "rules": [
                    {
                        "client_alias": "sonnet",
                        "tier": "balanced",
                        "preferred_patterns": ["claude-sonnet-6.0"],
                        "vendor_fallbacks": { "anthropic": "claude-sonnet-6.0" }
                    }
                ]
            }
        ]);
        let (kind, templates, inspected) =
            parse_synced_templates_payload(manifest.to_string().as_bytes()).unwrap();
        assert_eq!(kind, TemplateSyncSource::RemoteManifest);
        assert_eq!(inspected, 0);
        assert!(templates.iter().any(|t| t.id == "custom-team-template"));
        assert!(templates.iter().any(|t| t.id == "claude-code-standard"));
    }

    #[test]
    fn infers_qwen_and_minimax_vendors_and_resolves_fallbacks() {
        assert_eq!(
            infer_vendor_key(
                "ali",
                Some("https://dashscope.aliyuncs.com/compatible-mode/v1")
            ),
            Some("qwen")
        );
        assert_eq!(
            infer_vendor_key("mm", Some("https://api.minimax.chat/v1")),
            Some("minimax")
        );

        let tpl = find_builtin_template("cost-saver").unwrap();
        let qwen_res = resolve_template_for_provider(
            &tpl,
            "qwen",
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            &[],
        );
        assert_eq!(
            qwen_res
                .iter()
                .find(|r| r.client_alias == "haiku")
                .unwrap()
                .upstream_model,
            "qwen3.8-flash"
        );

        let mm_res = resolve_template_for_provider(
            &tpl,
            "minimax",
            Some("https://api.minimax.chat/v1"),
            &[],
        );
        assert_eq!(
            mm_res
                .iter()
                .find(|r| r.client_alias == "haiku")
                .unwrap()
                .upstream_model,
            "MiniMax-M3.1-Flash"
        );
    }

    #[test]
    fn all_templates_ignores_corrupt_and_stale_builtin_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let corrupt_path = dir.path().join("corrupt.json");
        std::fs::write(&corrupt_path, "{not valid json!!!").unwrap();
        let from_corrupt = all_templates_from_path(Some(&corrupt_path));
        assert!(from_corrupt.iter().any(|t| t.id == "claude-code-standard"));

        // Stale snapshot attempting to overwrite built-in "claude-code-standard" with old 4-1 models
        let stale_path = dir.path().join("stale.json");
        let stale_json = serde_json::json!([
            {
                "id": "claude-code-standard",
                "name": "Stale Snapshot",
                "description": "Old",
                "client_tool": "claude-code",
                "rules": [
                    {
                        "client_alias": "claude-opus-4",
                        "tier": "flagship",
                        "preferred_patterns": ["claude-opus-4-1"],
                        "vendor_fallbacks": { "anthropic": "claude-opus-4-1" }
                    }
                ]
            },
            {
                "id": "user-custom-tpl",
                "name": "User Custom",
                "description": "Custom",
                "client_tool": "claude-code",
                "rules": []
            }
        ]);
        std::fs::write(&stale_path, stale_json.to_string()).unwrap();

        let merged = all_templates_from_path(Some(&stale_path));
        let cc = merged
            .iter()
            .find(|t| t.id == "claude-code-standard")
            .unwrap();
        assert_eq!(cc.rules.len(), 3);
        assert_eq!(
            cc.rules[0]
                .vendor_fallbacks
                .get("anthropic")
                .map(String::as_str),
            Some("claude-opus-5-5")
        );
        assert!(merged.iter().any(|t| t.id == "user-custom-tpl"));
    }

    #[test]
    fn resolve_template_prevents_cross_tier_downgrade_except_cost_saver() {
        let agy = builtin_templates()
            .into_iter()
            .find(|t| t.id == "agy-gemini")
            .unwrap();
        let flash_rule = agy
            .rules
            .iter()
            .find(|r| r.client_alias == "gemini-2.5-flash")
            .unwrap();
        assert_eq!(flash_rule.tier, Tier::Fast);

        // Catalog only contains a Fast model (`gemini-3.8-flash`): Flagship (`gemini-2.5-pro`)
        // must NOT downgrade to `gemini-3.8-flash`, falling back to vendor or Unmatched instead.
        let catalog = vec!["gemini-3.8-flash".to_string()];
        let resolved = resolve_template_for_provider(&agy, "custom-gw", None, &catalog);
        let pro_rule = resolved
            .iter()
            .find(|r| r.client_alias == "gemini-2.5-pro")
            .unwrap();
        assert_ne!(pro_rule.upstream_model, "gemini-3.8-flash");
        assert_eq!(pro_rule.match_source, MatchSource::Unmatched);

        // `cost-saver` intentionally allows cross-tier downgrade to Fast/Aux models.
        let saver = builtin_templates()
            .into_iter()
            .find(|t| t.id == "cost-saver")
            .unwrap();
        let saver_resolved = resolve_template_for_provider(&saver, "custom-gw", None, &catalog);
        let saver_opus = saver_resolved
            .iter()
            .find(|r| r.client_alias == "opus")
            .unwrap();
        assert_eq!(saver_opus.upstream_model, "gemini-3.8-flash");
    }

    #[test]
    fn codex_standard_does_not_resolve_to_claude_on_relay() {
        let codex = builtin_templates()
            .into_iter()
            .find(|t| t.id == "codex-standard")
            .unwrap();
        let claude_only = vec![
            "claude-opus-5".to_string(),
            "claude-sonnet-5".to_string(),
            "claude-haiku-5-5".to_string(),
        ];
        let resolved = resolve_template_for_provider(
            &codex,
            "devops",
            Some("https://stargate.example.com/v1"),
            &claude_only,
        );
        assert!(resolved
            .iter()
            .all(|r| r.match_source == MatchSource::Unmatched && r.upstream_model.is_empty()));
    }

    #[test]
    fn codex_standard_resolves_openai_models() {
        let codex = builtin_templates()
            .into_iter()
            .find(|t| t.id == "codex-standard")
            .unwrap();
        let catalog = vec![
            "gpt-6.2-astra".to_string(),
            "gpt-6.2-sol".to_string(),
            "gpt-6-luna".to_string(),
        ];
        let resolved = resolve_template_for_provider(
            &codex,
            "devops",
            Some("https://stargate.example.com/v1"),
            &catalog,
        );
        assert_eq!(
            resolved
                .iter()
                .find(|r| r.client_alias == "o3")
                .unwrap()
                .upstream_model,
            "gpt-6.2-astra"
        );
        assert_eq!(
            resolved
                .iter()
                .find(|r| r.client_alias == "gpt-5")
                .unwrap()
                .upstream_model,
            "gpt-6.2-sol"
        );
        assert_eq!(
            resolved
                .iter()
                .find(|r| r.client_alias == "gpt-5-mini")
                .unwrap()
                .upstream_model,
            "gpt-6-luna"
        );
    }

    #[test]
    fn agy_gemini_does_not_resolve_to_claude() {
        let agy = builtin_templates()
            .into_iter()
            .find(|t| t.id == "agy-gemini")
            .unwrap();
        let claude_only = vec![
            "claude-opus-5".to_string(),
            "claude-sonnet-5".to_string(),
            "claude-haiku-5-5".to_string(),
        ];
        let resolved = resolve_template_for_provider(
            &agy,
            "devops",
            Some("https://stargate.example.com/v1"),
            &claude_only,
        );
        assert!(resolved
            .iter()
            .all(|r| r.match_source == MatchSource::Unmatched && r.upstream_model.is_empty()));
    }

    #[test]
    fn cost_saver_still_cross_vendor() {
        let saver = builtin_templates()
            .into_iter()
            .find(|t| t.id == "cost-saver")
            .unwrap();
        let claude_only = vec!["claude-haiku-5-5".to_string()];
        let resolved = resolve_template_for_provider(
            &saver,
            "devops",
            Some("https://stargate.example.com/v1"),
            &claude_only,
        );
        assert!(resolved
            .iter()
            .any(|r| r.upstream_model == "claude-haiku-5-5"));
    }

    #[test]
    fn resolve_existing_templates_path_prefers_primary_and_falls_back_to_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary/model_map_templates.json");
        let legacy = dir.path().join("legacy/model_map_templates.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, "[]").unwrap();

        assert_eq!(
            resolve_existing_templates_path(&primary, Some(&legacy)),
            legacy
        );

        std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
        std::fs::write(&primary, "[]").unwrap();
        assert_eq!(
            resolve_existing_templates_path(&primary, Some(&legacy)),
            primary
        );
    }

    #[test]
    fn builtin_templates_serialize_tier_matching_gui_union() {
        for tpl in builtin_templates() {
            let json = serde_json::to_value(&tpl).unwrap();
            for rule in json["rules"].as_array().unwrap() {
                let tier = rule["tier"].as_str().unwrap();
                assert!(
                    matches!(tier, "flagship" | "balanced" | "fast" | "aux"),
                    "unexpected serialized tier: {tier}"
                );
            }
        }
    }
}
