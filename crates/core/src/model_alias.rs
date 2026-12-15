use serde::{Deserialize, Serialize};

use crate::store::db::{Database, ProviderModelMap};

/// Capability tier in the Tier Routing v2 matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Flagship,
    Balanced,
    Fast,
    Aux,
}

impl Tier {
    pub const ALL: [Tier; 4] = [Tier::Flagship, Tier::Balanced, Tier::Fast, Tier::Aux];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Flagship => "flagship",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
            Self::Aux => "aux",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flagship" | "heavy" => Some(Self::Flagship),
            "balanced" | "standard" => Some(Self::Balanced),
            "fast" => Some(Self::Fast),
            "aux" => Some(Self::Aux),
            _ => None,
        }
    }
}

/// Ownership/provenance of a `tier_routes` or `model_overrides` cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteSource {
    Manual,
    Preset,
    Probe,
    Ai,
}

impl RouteSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Preset => "preset",
            Self::Probe => "probe",
            Self::Ai => "ai",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Self::Manual,
            "preset" => Self::Preset,
            "probe" => Self::Probe,
            "ai" => Self::Ai,
            _ => Self::Manual,
        }
    }
}

/// Result of running the pure 5-step model normalization pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedModel {
    pub raw: String,
    pub canonical: String,
    pub min_context: Option<u32>,
    pub inferred_tier: Option<Tier>,
}

/// Target placement when migrating legacy `model_mappings` rows into v2 tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationPlacement {
    MigrateToTier(Tier),
    KeepAsOverride,
}

fn parse_context_tag(tag: &str) -> Option<u32> {
    let inner = tag.trim().to_ascii_lowercase();
    if let Some(num_str) = inner.strip_suffix('m') {
        let val: f64 = num_str.parse().ok()?;
        if val.is_finite() && val > 0.0 {
            return Some((val * 1_000_000.0).round() as u32);
        }
    } else if let Some(num_str) = inner.strip_suffix('k') {
        let val: f64 = num_str.parse().ok()?;
        if val.is_finite() && val > 0.0 {
            return Some((val * 1_000.0).round() as u32);
        }
    }
    None
}

fn is_valid_yyyymmdd(s: &str) -> bool {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let year: u32 = s[0..4].parse().unwrap_or(0);
    let month: u32 = s[4..6].parse().unwrap_or(0);
    let day: u32 = s[6..8].parse().unwrap_or(0);
    (2020..=2039).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

pub(crate) fn dots_between_digits_to_hyphens(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'.'
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            out.push('-');
        } else {
            out.push(b as char);
        }
    }
    out
}

pub(crate) fn strip_vendor_prefixes_for_tier(s: &str) -> &str {
    let mut cur = s.trim();
    if let Some((_, tail)) = cur.rsplit_once('/') {
        cur = tail;
    }
    if let Some(rest) = cur.strip_prefix("anthropic.") {
        cur = rest;
    } else if let Some((region, rest)) = cur.split_once(".anthropic.") {
        if !region.is_empty()
            && region
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            cur = rest;
        }
    }
    cur
}

/// Infer the canonical upstream model vendor from a raw or prefixed model identifier.
///
/// Strips slash namespaces (e.g. `anthropic/`, `bedrock/`, `google/`) and Bedrock
/// vendor/region prefixes (e.g. `anthropic.`, `us.anthropic.`, `eu.anthropic.`,
/// `global.anthropic.`) before classifying.
pub fn model_vendor(model: &str) -> Option<&'static str> {
    let lower = model.trim().to_ascii_lowercase();
    let bare = strip_vendor_prefixes_for_tier(&lower);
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

fn infer_claude_tier(s: &str) -> Option<Tier> {
    if s.contains("opus") {
        Some(Tier::Flagship)
    } else if s.contains("sonnet") {
        Some(Tier::Balanced)
    } else if s.contains("haiku") {
        Some(Tier::Fast)
    } else {
        None
    }
}

fn infer_openai_tier(s: &str) -> Option<Tier> {
    let is_openai = s.starts_with("gpt")
        || s.starts_with("o1")
        || s.starts_with("o3")
        || s.starts_with("o4")
        || s.contains("codex")
        || s.contains("chatgpt");
    if !is_openai {
        return None;
    }
    if s.contains("-nano") || s.ends_with("nano") {
        Some(Tier::Aux)
    } else if s.contains("-mini") || s.ends_with("mini") {
        Some(Tier::Fast)
    } else if s.starts_with("o1")
        || s.starts_with("o3")
        || s.starts_with("o4")
        || s.contains("-pro")
        || s.contains("-max")
        || s.contains("-heavy")
        || s.contains("astra")
    {
        Some(Tier::Flagship)
    } else if s.contains("luna") {
        Some(Tier::Fast)
    } else if s.starts_with("gpt")
        || s.contains("codex")
        || s.contains("sol")
        || s.contains("terra")
    {
        Some(Tier::Balanced)
    } else {
        None
    }
}

fn infer_qwen_tier(s: &str) -> Option<Tier> {
    if !s.contains("qwen") {
        return None;
    }
    if s.contains("max") {
        Some(Tier::Flagship)
    } else if s.contains("flash") || s.contains("turbo") || s.contains("mini") {
        Some(Tier::Fast)
    } else if s.contains("plus") || s.contains("coder") {
        Some(Tier::Balanced)
    } else {
        None
    }
}

fn infer_deepseek_tier(s: &str) -> Option<Tier> {
    if !s.contains("deepseek") {
        return None;
    }
    if s.contains("reasoner") || s.contains("-r1") || s.contains("v4-pro") {
        Some(Tier::Flagship)
    } else if s.contains("flash") {
        Some(Tier::Fast)
    } else if s.contains("chat") || s.contains("v3") || s.contains("v4") {
        Some(Tier::Balanced)
    } else {
        None
    }
}

fn infer_gemini_tier(s: &str) -> Option<Tier> {
    if !s.contains("gemini") {
        return None;
    }
    if s.contains("flash-lite") || s.contains("carbon") {
        Some(Tier::Aux)
    } else if s.contains("flash") {
        Some(Tier::Fast)
    } else if s.contains("pro") || s.contains("neon") || s.contains("ultra") {
        Some(Tier::Flagship)
    } else if s.contains("hydrogen") {
        Some(Tier::Balanced)
    } else {
        None
    }
}

fn infer_glm_tier(s: &str) -> Option<Tier> {
    if !s.contains("glm") {
        return None;
    }
    if s.contains("flash-lite") {
        Some(Tier::Aux)
    } else if s.contains("flash") || s.contains("-air") {
        Some(Tier::Fast)
    } else if s.contains("max") || s.contains("ultra") {
        Some(Tier::Flagship)
    } else if s.contains("plus") || s.contains("glm-5") || s.contains("glm-4") {
        Some(Tier::Balanced)
    } else {
        None
    }
}

fn infer_tier_for_tool(tool: &str, canonical: &str) -> Option<Tier> {
    let bare = strip_vendor_prefixes_for_tier(canonical);
    if let Some(t) = Tier::parse(bare) {
        return Some(t);
    }

    match tool.trim().to_ascii_lowercase().as_str() {
        "claude-code" | "claude" => infer_claude_tier(bare),
        "codex" => infer_openai_tier(bare),
        "agy" => infer_gemini_tier(bare)
            .or_else(|| infer_claude_tier(bare))
            .or_else(|| infer_openai_tier(bare))
            .or_else(|| infer_deepseek_tier(bare))
            .or_else(|| infer_qwen_tier(bare))
            .or_else(|| infer_glm_tier(bare)),
        _ => infer_claude_tier(bare)
            .or_else(|| infer_openai_tier(bare))
            .or_else(|| infer_qwen_tier(bare))
            .or_else(|| infer_deepseek_tier(bare))
            .or_else(|| infer_gemini_tier(bare))
            .or_else(|| infer_glm_tier(bare)),
    }
}

/// Pure 5-step model normalization pipeline:
/// 1. trim + ASCII lowercase
/// 2. extract & strip trailing `[1m]` / `[200k]` / `[1.5m]` -> `min_context` (preserve `[beta]`)
/// 3. loop-strip trailing `-latest`, `@YYYYMMDD`, `-YYYYMMDD` (2020–2039)
/// 4. convert `.` between digits to `-` (`5.5` -> `5-5`), preserving vendor prefixes
/// 5. infer `Tier` scoped by `tool`
pub fn normalize_model(tool: &str, raw_model: &str) -> NormalizedModel {
    let trimmed = raw_model.trim();
    let mut s = trimmed.to_ascii_lowercase();
    let mut min_context = None;

    if s.ends_with(']') {
        if let Some(open_idx) = s.rfind('[') {
            let tag = &s[open_idx + 1..s.len() - 1];
            if let Some(ctx) = parse_context_tag(tag) {
                min_context = Some(ctx);
                s = s[..open_idx].trim_end().to_string();
            }
        }
    }

    loop {
        if let Some(rest) = s.strip_suffix("-latest") {
            s = rest.to_string();
            continue;
        }
        if s.len() > 9 {
            let split_at = s.len() - 9;
            let sep = s.as_bytes()[split_at];
            let date_part = &s[split_at + 1..];
            if (sep == b'-' || sep == b'@') && is_valid_yyyymmdd(date_part) {
                s = s[..split_at].to_string();
                continue;
            }
        }
        break;
    }

    let canonical = dots_between_digits_to_hyphens(&s);
    let inferred_tier = infer_tier_for_tool(tool, &canonical);

    NormalizedModel {
        raw: trimmed.to_string(),
        canonical,
        min_context,
        inferred_tier,
    }
}

/// Classify a legacy `model_mappings.client_model` entry for v2 migration.
pub fn classify_for_migration(tool: &str, client_model: &str) -> MigrationPlacement {
    let norm = normalize_model(tool, client_model);
    if norm.min_context.is_some() {
        return MigrationPlacement::KeepAsOverride;
    }
    match norm.inferred_tier {
        Some(tier) => MigrationPlacement::MigrateToTier(tier),
        None => MigrationPlacement::KeepAsOverride,
    }
}

/// Strip known non-semantic client suffixes (e.g. `[1m]`) and normalize casing/whitespace
/// for model mapping lookup.
pub fn normalize_client_model(model: &str) -> String {
    let s = model.trim().to_ascii_lowercase();
    let s = s.strip_suffix("[1m]").unwrap_or(&s).trim_end();
    s.to_string()
}

/// Identify the stable Claude family alias (`opus`, `sonnet`, `haiku`) from a
/// versioned client model name so newer client releases reuse family mappings.
pub fn client_model_family(model: &str) -> Option<&'static str> {
    let s = normalize_client_model(model);
    if s.contains("opus") {
        Some("opus")
    } else if s.contains("sonnet") {
        Some("sonnet")
    } else if s.contains("haiku") {
        Some("haiku")
    } else {
        None
    }
}

/// Resolve per-provider model mappings for `client_model` in priority order:
/// 1. Exact `client_model` match
/// 2. Normalized `client_model` match (e.g. stripping `[1m]`)
/// 3. Claude family alias fallback (`opus` / `sonnet` / `haiku`)
pub fn resolve_client_mappings(db: &Database, client_model: &str) -> Option<ProviderModelMap> {
    let trimmed = client_model.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(map) = db.get_mappings_for_client_model(trimmed) {
        if !map.is_empty() {
            return Some(map);
        }
    }

    let normalized = normalize_client_model(trimmed);
    if !normalized.is_empty() && normalized != trimmed {
        if let Ok(map) = db.get_mappings_for_client_model(&normalized) {
            if !map.is_empty() {
                return Some(map);
            }
        }
    }

    if let Some(family) = client_model_family(&normalized) {
        if family != trimmed && family != normalized {
            if let Ok(map) = db.get_mappings_for_client_model(family) {
                if !map.is_empty() {
                    return Some(map);
                }
            }
        }
    }

    None
}

/// Pure in-memory equivalent of [`resolve_client_mappings`] over a preloaded
/// [`ModelMappings`] snapshot (`RoutingState.legacy_model_mappings`).
pub fn resolve_client_mappings_from_map(
    mappings: &crate::store::db::ModelMappings,
    client_model: &str,
) -> Option<ProviderModelMap> {
    let trimmed = client_model.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(map) = mappings.get(trimmed).filter(|m| !m.is_empty()) {
        return Some(map.clone());
    }

    let normalized = normalize_client_model(trimmed);
    if !normalized.is_empty() && normalized != trimmed {
        if let Some(map) = mappings.get(&normalized).filter(|m| !m.is_empty()) {
            return Some(map.clone());
        }
    }

    if let Some(family) = client_model_family(&normalized) {
        if family != trimmed && family != normalized {
            if let Some(map) = mappings.get(family).filter(|m| !m.is_empty()) {
                return Some(map.clone());
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::db::Database;

    #[test]
    fn normalize_model_handles_context_dates_dots_and_prefixes() {
        let n1 = normalize_model("claude-code", "  CLAUDE-SONNET-5.5[1m]  ");
        assert_eq!(n1.canonical, "claude-sonnet-5-5");
        assert_eq!(n1.min_context, Some(1_000_000));
        assert_eq!(n1.inferred_tier, Some(Tier::Balanced));

        let n2 = normalize_model("claude-code", "claude-haiku-4-5-20251001");
        assert_eq!(n2.canonical, "claude-haiku-4-5");
        assert_eq!(n2.inferred_tier, Some(Tier::Fast));

        let n3 = normalize_model("claude-code", "us.anthropic.claude-opus-5.5-latest");
        assert_eq!(n3.canonical, "us.anthropic.claude-opus-5-5");
        assert_eq!(n3.inferred_tier, Some(Tier::Flagship));

        // Non-length bracket tag and non-date 8-digit/32b suffixes preserved
        let n4 = normalize_model("*", "qwen3-32b[beta]");
        assert_eq!(n4.canonical, "qwen3-32b[beta]");
        assert_eq!(n4.min_context, None);

        let n5 = normalize_model("*", "custom-12345678");
        assert_eq!(n5.canonical, "custom-12345678");
    }

    #[test]
    fn infer_tier_is_scoped_by_tool() {
        // claude-code does not recognize gpt/qwen
        assert_eq!(
            normalize_model("claude-code", "gpt-6.2-sol").inferred_tier,
            None
        );
        assert_eq!(
            normalize_model("claude-code", "qwen3.8-max").inferred_tier,
            None
        );

        // codex does not recognize sonnet
        assert_eq!(
            normalize_model("codex", "claude-sonnet-5-5").inferred_tier,
            None
        );
        assert_eq!(
            normalize_model("codex", "gpt-6.2-astra").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(
            normalize_model("codex", "gpt-5-mini").inferred_tier,
            Some(Tier::Fast)
        );
        assert_eq!(
            normalize_model("codex", "o4-mini").inferred_tier,
            Some(Tier::Fast)
        );

        // P0-1: 'gemini' contains substring 'mini' and must NEVER match OpenAI mini -> Fast
        assert_eq!(normalize_model("agy", "gemini-4-argon").inferred_tier, None);
        assert_eq!(
            normalize_model("agy", "gemini-5-random").inferred_tier,
            None
        );
        assert_eq!(normalize_model("*", "gemini-4-argon").inferred_tier, None);

        // multi-vendor tool recognizes all
        assert_eq!(
            normalize_model("open-code", "qwen3.8-max").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(
            normalize_model("open-code", "deepseek-v4.1-flash").inferred_tier,
            Some(Tier::Fast)
        );
    }

    #[test]
    fn classify_for_migration_keeps_1m_and_unknown_as_override() {
        assert_eq!(
            classify_for_migration("*", "claude-sonnet-5-5[1m]"),
            MigrationPlacement::KeepAsOverride
        );
        assert_eq!(
            classify_for_migration("*", "my-private-model"),
            MigrationPlacement::KeepAsOverride
        );
        assert_eq!(
            classify_for_migration("*", "claude-opus-4"),
            MigrationPlacement::MigrateToTier(Tier::Flagship)
        );
    }

    #[test]
    fn normalize_client_model_strips_1m_and_normalizes_case() {
        assert_eq!(
            normalize_client_model("claude-sonnet-5-5[1m]"),
            "claude-sonnet-5-5"
        );
        assert_eq!(
            normalize_client_model("  CLAUDE-OPUS-5-5[1m]  "),
            "claude-opus-5-5"
        );
        assert_eq!(normalize_client_model("gpt-6.2-sol"), "gpt-6.2-sol");
        assert_eq!(
            normalize_client_model("custom-model[200k]"),
            "custom-model[200k]"
        );
    }

    #[test]
    fn client_model_family_identifies_claude_families_only() {
        assert_eq!(client_model_family("claude-opus-4"), Some("opus"));
        assert_eq!(client_model_family("claude-opus-5-5"), Some("opus"));
        assert_eq!(client_model_family("claude-sonnet-5-5[1m]"), Some("sonnet"));
        assert_eq!(client_model_family("claude-haiku-5-5"), Some("haiku"));
        assert_eq!(client_model_family("gpt-6.2"), None);
        assert_eq!(client_model_family("my-custom-model"), None);
    }

    #[test]
    fn resolve_client_mappings_follows_exact_normalized_family_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.db")).unwrap();

        db.set_model_mapping("sonnet", "devops", "family-sonnet")
            .unwrap();
        db.set_model_mapping("claude-sonnet-5-5", "devops", "normalized-sonnet")
            .unwrap();
        db.set_model_mapping("claude-sonnet-5-5[1m]", "devops", "exact-1m-sonnet")
            .unwrap();

        // 1. Exact wins over normalized & family
        let m_exact = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_exact.get("devops").unwrap(), "exact-1m-sonnet");

        // 2. Remove exact -> normalized wins over family
        db.remove_model_mapping("claude-sonnet-5-5[1m]", None)
            .unwrap();
        let m_norm = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_norm.get("devops").unwrap(), "normalized-sonnet");

        // 3. Remove normalized -> family wins
        db.remove_model_mapping("claude-sonnet-5-5", None).unwrap();
        let m_fam = resolve_client_mappings(&db, "claude-sonnet-5-5[1m]").unwrap();
        assert_eq!(m_fam.get("devops").unwrap(), "family-sonnet");

        // 4. Non-Claude model does not hit Claude family fallback
        assert!(resolve_client_mappings(&db, "gpt-6.2").is_none());
    }

    #[test]
    fn model_vendor_normalizes_slash_and_bedrock_prefixes() {
        assert_eq!(model_vendor("claude-sonnet-5-5"), Some("anthropic"));
        assert_eq!(
            model_vendor("anthropic.claude-3-5-sonnet"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("us.anthropic.claude-sonnet-4"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("eu.anthropic.claude-3-7-sonnet-20250219-v1:0"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("global.anthropic.claude-opus-4-1"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("bedrock/us.anthropic.claude-sonnet-4-5-v1:0"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("anthropic/claude-sonnet-4-6"),
            Some("anthropic")
        );
        assert_eq!(
            model_vendor("  US.Anthropic.Claude-Haiku-4-5 "),
            Some("anthropic")
        );

        assert_eq!(model_vendor("gemini-4-hydrogen"), Some("gemini"));
        assert_eq!(model_vendor("google/gemini-2.5-pro"), Some("gemini"));
        assert_eq!(model_vendor("glm-5.3"), Some("glm"));
        assert_eq!(model_vendor("z-ai/glm-5.3"), Some("glm"));
        assert_eq!(model_vendor("deepseek-v4-pro"), Some("deepseek"));
        assert_eq!(model_vendor("gpt-5"), Some("openai"));
        assert_eq!(model_vendor("kimi-k2"), Some("kimi"));
        assert_eq!(model_vendor("qwen3-coder"), Some("qwen"));
        assert_eq!(model_vendor("minimax-m2"), Some("minimax"));

        assert_eq!(model_vendor("mystery-custom-model"), None);
        assert_eq!(model_vendor(""), None);
    }

    #[test]
    fn infer_glm_tier_works_for_default_and_agy_without_polluting_claude_or_codex() {
        let balanced = normalize_model("pi", "glm-5.3");
        assert_eq!(balanced.canonical, "glm-5-3");
        assert_eq!(balanced.inferred_tier, Some(Tier::Balanced));

        assert_eq!(
            normalize_model("pi", "glm-5.3-flash").inferred_tier,
            Some(Tier::Fast)
        );
        assert_eq!(
            normalize_model("pi", "glm-4.5-air").inferred_tier,
            Some(Tier::Fast)
        );
        assert_eq!(
            normalize_model("pi", "glm-4.5-flash").inferred_tier,
            Some(Tier::Fast)
        );
        assert_eq!(
            normalize_model("pi", "glm-4.5-flash-lite").inferred_tier,
            Some(Tier::Aux)
        );
        assert_eq!(
            normalize_model("pi", "glm-4.6").inferred_tier,
            Some(Tier::Balanced)
        );
        assert_eq!(
            normalize_model("pi", "glm-4.5").inferred_tier,
            Some(Tier::Balanced)
        );
        assert_eq!(
            normalize_model("pi", "glm-4-plus").inferred_tier,
            Some(Tier::Balanced)
        );
        assert_eq!(
            normalize_model("pi", "z-ai/glm-5.3").inferred_tier,
            Some(Tier::Balanced)
        );
        assert_eq!(
            normalize_model("pi", "glm-5-max").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(
            normalize_model("pi", "glm-4-ultra").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(normalize_model("pi", "glm-unknown").inferred_tier, None);

        // Fallback works across other generic tools and agy
        assert_eq!(
            normalize_model("opencode", "glm-5.3").inferred_tier,
            Some(Tier::Balanced)
        );
        assert_eq!(
            normalize_model("agy", "glm-5.3-flash").inferred_tier,
            Some(Tier::Fast)
        );

        // Dedicated claude / codex tools must NOT classify GLM models
        assert_eq!(normalize_model("claude", "glm-5.3").inferred_tier, None);
        assert_eq!(
            normalize_model("claude-code", "glm-5.3").inferred_tier,
            None
        );
        assert_eq!(normalize_model("codex", "glm-5.3").inferred_tier, None);

        // Existing non-GLM inferences remain unaffected
        assert_eq!(
            normalize_model("pi", "deepseek-v4-pro").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(
            normalize_model("pi", "qwen3.8-max").inferred_tier,
            Some(Tier::Flagship)
        );
        assert_eq!(
            normalize_model("agy", "gemini-4-hydrogen").inferred_tier,
            Some(Tier::Balanced)
        );
    }
}
