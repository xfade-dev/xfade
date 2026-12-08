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

/// Single tier/alias rule inside a [`ModelMapTemplate`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemplateAliasRule {
    pub client_alias: String,
    pub tier: Tier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_model: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_hint: Option<String>,
}

const BUILTIN_TEMPLATES_JSON: &str = include_str!("../../assets/model_map_templates.json");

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

/// Versioned envelope written by [`sync_model_map_templates`] so freshly synced
/// built-in model updates apply to the current binary while automatically
/// expiring across binary upgrades (preventing stale snapshots from shadowing
/// upgraded built-in defaults).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SyncedTemplatesEnvelope {
    pub binary_version: String,
    pub templates: Vec<ModelMapTemplate>,
}

enum LoadedCustomTemplates {
    /// Legacy or hand-edited bare array: custom template IDs are appended, while
    /// built-in IDs are ignored as unversioned/stale snapshots.
    BareArray(Vec<ModelMapTemplate>),
    /// Versioned sync output: custom IDs are always appended; built-in dynamic
    /// fields (`recommended_model`, `preferred_patterns`, `vendor_fallbacks`)
    /// merge onto built-in rules iff `binary_version == CARGO_PKG_VERSION`.
    Versioned(SyncedTemplatesEnvelope),
}

fn merge_synced_builtin_template(base: &mut ModelMapTemplate, synced: &ModelMapTemplate) {
    for rule in &mut base.rules {
        if let Some(sr) = synced
            .rules
            .iter()
            .find(|r| r.client_alias == rule.client_alias && r.tier == rule.tier)
        {
            if sr.recommended_model.is_some() {
                rule.recommended_model = sr.recommended_model.clone();
            }
            if !sr.preferred_patterns.is_empty() {
                rule.preferred_patterns = sr.preferred_patterns.clone();
            }
            for (k, v) in &sr.vendor_fallbacks {
                rule.vendor_fallbacks.insert(k.clone(), v.clone());
            }
        }
    }
}

pub fn all_templates_from_path(custom_path: Option<&std::path::Path>) -> Vec<ModelMapTemplate> {
    let mut templates = builtin_templates();
    let Some(loaded) = custom_path.and_then(load_custom_templates_from) else {
        return templates;
    };
    match loaded {
        LoadedCustomTemplates::BareArray(custom) => {
            for t in custom {
                if !templates.iter().any(|existing| existing.id == t.id) {
                    templates.push(t);
                }
            }
        }
        LoadedCustomTemplates::Versioned(env) => {
            let current_ver = env!("CARGO_PKG_VERSION");
            let apply_builtin_updates = env.binary_version == current_ver;
            for t in env.templates {
                if let Some(existing) = templates.iter_mut().find(|e| e.id == t.id) {
                    if apply_builtin_updates {
                        merge_synced_builtin_template(existing, &t);
                    }
                } else {
                    templates.push(t);
                }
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
    serde_json::from_str(BUILTIN_TEMPLATES_JSON)
        .expect("built-in assets/model_map_templates.json must parse")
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
            if !crate::store::secrets::StderrHintGuard::is_suppressed() {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| {
                    eprintln!(
                        "[xfade] warning: loading custom model_map_templates.json from legacy path {}; new writes go to {}",
                        legacy_path.display(),
                        primary.display()
                    );
                });
            }
            return legacy_path.to_path_buf();
        }
    }
    primary.to_path_buf()
}

fn load_custom_templates_from(path: &std::path::Path) -> Option<LoadedCustomTemplates> {
    let raw = std::fs::read_to_string(path).ok()?;
    if let Ok(env) = serde_json::from_str::<SyncedTemplatesEnvelope>(&raw) {
        return Some(LoadedCustomTemplates::Versioned(env));
    }
    serde_json::from_str::<Vec<ModelMapTemplate>>(&raw)
        .ok()
        .map(LoadedCustomTemplates::BareArray)
}

mod matching;
mod sync;

use matching::*;

pub use matching::{
    candidate_models_for_rule, infer_vendor_key, resolve_template_auto_mix,
    resolve_template_for_provider, resolve_template_with_provider,
};
pub use sync::{
    derive_templates_from_openrouter_bytes, model_map_templates_path,
    parse_synced_templates_payload, reset_custom_templates, sync_model_map_templates,
    sync_model_map_templates_with_db, TemplateSyncResult, TemplateSyncSource,
};

#[cfg(test)]
mod tests;
