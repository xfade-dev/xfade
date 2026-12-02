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

fn is_channel_wrapper(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.contains("-azure")
        || lower.contains("-bedrock")
        || lower.contains("-vertex")
        || lower.contains(":free")
        || lower.contains(":beta")
        || lower.contains(":extended")
}

fn is_prerelease_variant(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.contains("-preview")
        || lower.contains("-exp")
        || lower.contains("-alpha")
        || lower.contains("-beta")
        || lower.ends_with("-latest")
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
    let new_wrap = is_channel_wrapper(new_cand);
    let cur_wrap = is_channel_wrapper(cur_cand);
    if new_wrap != cur_wrap {
        return !new_wrap;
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
    let new_pre = is_prerelease_variant(new_cand);
    let cur_pre = is_prerelease_variant(cur_cand);
    if new_pre != cur_pre {
        return !new_pre;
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
        "cost-saver" | "hybrid-flagship-aux" => None,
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
            "qwen4-max",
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
            "qwen3.8-plus",
            "qwen-plus",
            "qwen3.7-plus",
            "minimax-m2.7",
            "chat",
            "v3",
            "plus",
            "k2.7",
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
    if let Some((_, m)) = best {
        return Some(m.to_string());
    }
    if allow_downgrade {
        match tier {
            Tier::Flagship => {
                return match_tier_in_catalog(Tier::Balanced, catalog, true, expected_vendor)
                    .or_else(|| match_tier_in_catalog(Tier::Fast, catalog, true, expected_vendor));
            }
            Tier::Balanced => {
                return match_tier_in_catalog(Tier::Fast, catalog, true, expected_vendor);
            }
            Tier::Fast | Tier::Aux => {}
        }
    }
    None
}

fn can_use_recommended_preset(
    provider_vendor: Option<&str>,
    expected_vendor: Option<&str>,
) -> bool {
    match (provider_vendor, expected_vendor) {
        (None, _) => true,
        (Some("openrouter"), _) => true,
        (Some(pv), Some(ev)) => pv == ev,
        (Some(_), None) => true,
    }
}

/// Resolve every rule in `template` for `provider_id` using discovered upstream models
/// first, then vendor/best-practice fallbacks when unprobed.
pub fn resolve_template_for_provider(
    template: &ModelMapTemplate,
    provider_id: &str,
    provider_base_url: Option<&str>,
    discovered_models: &[String],
) -> Vec<ResolvedTemplateRule> {
    let vendor = infer_vendor_key(provider_id, provider_base_url);
    let allow_downgrade = template.id == "cost-saver";
    let expected_vendor = template_primary_vendor(&template.id);
    let catalog_empty = discovered_models.is_empty();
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
                    role_hint: r.role_hint.clone(),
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
                    role_hint: r.role_hint.clone(),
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
                    role_hint: r.role_hint.clone(),
                }
            } else if catalog_empty && can_use_recommended_preset(vendor, expected_vendor) {
                if let Some(m) = r
                    .recommended_model
                    .as_deref()
                    .filter(|m| !m.trim().is_empty() && is_vendor_allowed(m, expected_vendor))
                {
                    ResolvedTemplateRule {
                        client_alias: r.client_alias.clone(),
                        provider_id: provider_id.to_string(),
                        upstream_model: m.to_string(),
                        tier: r.tier,
                        match_source: MatchSource::Fallback,
                        role_hint: r.role_hint.clone(),
                    }
                } else {
                    ResolvedTemplateRule {
                        client_alias: r.client_alias.clone(),
                        provider_id: provider_id.to_string(),
                        upstream_model: String::new(),
                        tier: r.tier,
                        match_source: MatchSource::Unmatched,
                        role_hint: r.role_hint.clone(),
                    }
                }
            } else {
                ResolvedTemplateRule {
                    client_alias: r.client_alias.clone(),
                    provider_id: provider_id.to_string(),
                    upstream_model: String::new(),
                    tier: r.tier,
                    match_source: MatchSource::Unmatched,
                    role_hint: r.role_hint.clone(),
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

fn is_local_provider_url(url: Option<&str>) -> bool {
    let lower = url.unwrap_or("").to_ascii_lowercase();
    lower.contains("127.0.0.1") || lower.contains("localhost") || lower.contains(":11434")
}

/// Enumerate eligible upstream model candidates from `discovered_models` for a
/// single template rule, ordered from best automatic match to broader fallback
/// models on the same provider so interactive editors can cycle cleanly.
pub fn candidate_models_for_rule(
    template: &ModelMapTemplate,
    rule: &TemplateAliasRule,
    discovered_models: &[String],
) -> Vec<String> {
    if discovered_models.is_empty() {
        return Vec::new();
    }
    let allow_downgrade = template.id == "cost-saver";
    let expected_vendor = template_primary_vendor(&template.id);
    let mut ranked: Vec<(u8, usize, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // 1. Preferred pattern matches
    for (pat_idx, pat) in rule.preferred_patterns.iter().enumerate() {
        let p = pat.to_ascii_lowercase();
        for cand in discovered_models {
            if !is_vendor_allowed(cand, expected_vendor) {
                continue;
            }
            if !allow_downgrade && is_cross_tier_downgrade(cand, rule.tier) {
                continue;
            }
            let c = cand.to_ascii_lowercase();
            let tail = c.rsplit('/').next().unwrap_or(&c);
            let sub = if c == p {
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
            if let Some(sub_rank) = sub {
                if seen.insert(cand.clone()) {
                    ranked.push((0, pat_idx * 10 + sub_rank, cand.clone()));
                }
            }
        }
    }

    // 2. Same-tier models matching expected vendor, then any vendor (for multi-model gateways)
    for (bucket, require_vendor) in [(1u8, true), (2u8, false)] {
        for cand in discovered_models {
            if seen.contains(cand) {
                continue;
            }
            if require_vendor && !is_vendor_allowed(cand, expected_vendor) {
                continue;
            }
            let inferred = crate::model_alias::normalize_model("*", cand).inferred_tier;
            if inferred == Some(rule.tier) {
                seen.insert(cand.clone());
                ranked.push((bucket, 0, cand.clone()));
            }
        }
    }

    // 3. Remaining models from catalog so user can always override manually
    for cand in discovered_models {
        if seen.insert(cand.clone()) {
            ranked.push((3, 0, cand.clone()));
        }
    }

    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| is_channel_wrapper(&a.2).cmp(&is_channel_wrapper(&b.2)))
            .then_with(|| {
                let (va, da) = extract_version_key(&a.2);
                let (vb, db) = extract_version_key(&b.2);
                vb.cmp(&va).then_with(|| db.cmp(&da))
            })
            .then_with(|| is_prerelease_variant(&a.2).cmp(&is_prerelease_variant(&b.2)))
            .then_with(|| a.2.cmp(&b.2))
    });
    ranked.into_iter().map(|(_, _, m)| m).collect()
}

/// Resolve every rule in `template` across all registered `providers` (`*` Auto-Mix),
/// choosing the best `(provider_id, upstream_model)` per rule based on probed
/// catalogs, active/local affinity (for `cost-saver` or `Fast`/`Aux` rules), and
/// vendor fallbacks.
pub fn resolve_template_auto_mix(
    template: &ModelMapTemplate,
    providers: &[Provider],
    catalogs: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<ResolvedTemplateRule> {
    if providers.is_empty() {
        return resolve_template_for_provider(template, "*", None, &[]);
    }

    let per_provider: Vec<(&Provider, Vec<ResolvedTemplateRule>)> = providers
        .iter()
        .map(|p| {
            let cat = catalogs.get(&p.id).map(Vec::as_slice).unwrap_or(&[]);
            (
                p,
                resolve_template_with_provider(template, Some(p), &p.id, cat),
            )
        })
        .collect();

    template
        .rules
        .iter()
        .enumerate()
        .map(|(rule_idx, rule)| {
            let mut best: Option<((u8, u8, u8, usize), ResolvedTemplateRule)> = None;
            for (prov_idx, (p, resolved_rules)) in per_provider.iter().enumerate() {
                let Some(cand) = resolved_rules.get(rule_idx) else {
                    continue;
                };
                if cand.upstream_model.trim().is_empty() {
                    continue;
                }
                let src_score: u8 = match cand.match_source {
                    MatchSource::ProbeExact => 3,
                    MatchSource::ProbeTier => 2,
                    MatchSource::Fallback => 1,
                    MatchSource::Unmatched => 0,
                };
                let is_local = is_local_provider_url(p.base_url.as_deref());
                let affinity_score: u8 =
                    if template.id == "cost-saver" || matches!(rule.tier, Tier::Fast | Tier::Aux) {
                        if is_local {
                            2
                        } else if p.is_active {
                            1
                        } else {
                            0
                        }
                    } else if p.is_active {
                        2
                    } else if !is_local {
                        1
                    } else {
                        0
                    };
                let official_penalty: u8 = u8::from(p.base_url.is_some());
                let key = (
                    src_score,
                    affinity_score,
                    official_penalty,
                    usize::MAX - prov_idx,
                );
                if best.as_ref().is_none_or(|(best_key, _)| key > *best_key) {
                    best = Some((key, cand.clone()));
                }
            }
            best.map(|(_, r)| r)
                .unwrap_or_else(|| ResolvedTemplateRule {
                    client_alias: rule.client_alias.clone(),
                    provider_id: "*".to_string(),
                    upstream_model: String::new(),
                    tier: rule.tier,
                    match_source: MatchSource::Unmatched,
                    role_hint: rule.role_hint.clone(),
                })
        })
        .collect()
}
