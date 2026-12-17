use super::*;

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

pub(crate) fn save_custom_templates_to_path(
    path: &std::path::Path,
    templates: &[ModelMapTemplate],
) -> crate::error::Result<()> {
    let envelope = SyncedTemplatesEnvelope {
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        templates: templates.to_vec(),
    };
    let json = serde_json::to_string_pretty(&envelope)?;
    crate::fsutil::write_private(path, json.as_bytes())?;
    Ok(())
}

fn save_custom_templates(templates: &[ModelMapTemplate]) -> crate::error::Result<PathBuf> {
    let path = custom_templates_path().ok_or_else(|| crate::error::CoreError::ConfigParse {
        path: "model_map_templates.json".into(),
        msg: "could not determine user config directory".to_string(),
    })?;
    save_custom_templates_to_path(&path, templates)?;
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
                        rule.recommended_model = Some(best.bare_id.clone());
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
    sync_model_map_templates_with_db(None, url, dry_run).await
}

/// Same as [`sync_model_map_templates`], enforcing `db.is_domain_allowed` on `target_url`
/// when a [`crate::store::db::Database`] handle is supplied.
pub async fn sync_model_map_templates_with_db(
    db: Option<&crate::store::db::Database>,
    url: Option<&str>,
    dry_run: bool,
) -> crate::error::Result<TemplateSyncResult> {
    let target_url = url.unwrap_or(crate::proxy::DEFAULT_OPENROUTER_MODELS_URL);
    if let Some(db) = db {
        if !matches!(db.is_domain_allowed(target_url), Ok(true)) {
            return Err(crate::error::CoreError::Proxy(format!(
                "blocked by egress policy: {target_url} is not in the registered domain allowlist"
            )));
        }
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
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

    const MAX_BODY_BYTES: usize = 25 * 1024 * 1024;
    let bytes =
        crate::proxy::pricing_sync::read_response_bytes_capped(res, MAX_BODY_BYTES, target_url)
            .await?;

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
