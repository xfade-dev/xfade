use super::*;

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
pub(super) fn extract_version_key(model_id: &str) -> (Vec<u32>, u32) {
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

pub(super) fn template_primary_vendor(template_id: &str) -> Option<&'static str> {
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

pub(super) fn match_preferred_in_catalog(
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

pub(super) fn match_tier_in_catalog(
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
