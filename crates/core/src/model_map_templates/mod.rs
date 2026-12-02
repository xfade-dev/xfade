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

fn load_custom_templates_from(path: &std::path::Path) -> Option<Vec<ModelMapTemplate>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<ModelMapTemplate>>(&raw).ok()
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
    TemplateSyncResult, TemplateSyncSource,
};

#[cfg(test)]
mod tests;
