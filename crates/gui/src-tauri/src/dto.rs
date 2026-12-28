use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use xfade_core::models::{ProviderProtocol, ToolKind};
use xfade_core::presets::Preset;

// CircuitDto is moved down into core; the GUI reuses it directly (avoiding duplication).
pub use xfade_core::proxy::status::CircuitDto;

#[derive(Serialize, Deserialize)]
pub struct AddProviderInput {
    pub id: String,
    pub tool: ToolKind,
    pub base_url: Option<String>,
    pub key: Option<String>,
    #[serde(default)]
    pub protocol: Option<ProviderProtocol>,
    #[serde(default)]
    pub extra: serde_json::Value,
    /// Official login provider; when false, blank base_url/model use global defaults.
    #[serde(default)]
    pub official: bool,
}

#[derive(Serialize, Deserialize)]
pub struct UpdateProviderInput {
    pub id: String,
    pub tool: ToolKind,
    pub base_url: Option<String>,
    pub key: Option<String>,
    #[serde(default)]
    pub protocol: Option<ProviderProtocol>,
    #[serde(default)]
    pub extra: serde_json::Value,
}

#[derive(Serialize)]
pub struct PresetDto {
    pub id: String,
    pub label: String,
    pub base_url: Option<String>,
    pub extra: serde_json::Value,
    pub is_official: bool,
}

impl From<Preset> for PresetDto {
    fn from(p: Preset) -> Self {
        let is_official = p.is_official();
        Self {
            id: p.id,
            label: p.label,
            base_url: p.base_url,
            extra: p.extra,
            is_official,
        }
    }
}

#[derive(Serialize)]
pub struct ProxyStatus {
    pub running: bool,
    pub managed: bool,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub auth_enabled: bool,
    pub auth_error: bool,
    pub circuits: Vec<CircuitDto>,
}

/// Live proxy routing/failover flags stored in SQLite `proxy_state`.
/// Changes take effect on the next request without restarting the daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyFlagsDto {
    pub smart_enabled: bool,
    pub failover_4xx: bool,
    pub handover_auto_inject: bool,
    pub routing_v2_exec: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ProxyFlagsInput {
    pub smart_enabled: Option<bool>,
    pub failover_4xx: Option<bool>,
    pub handover_auto_inject: Option<bool>,
    pub routing_v2_exec: Option<bool>,
}

#[derive(Serialize, Deserialize)]
pub struct RoutesDto {
    pub routes: Vec<String>,
    pub model_override: Option<String>,
    pub target_protocol: String,
    #[serde(default)]
    pub route_models: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub struct ModelMappingDto {
    pub alias: String,
    pub provider_id: String,
    pub upstream_model: String,
}

#[derive(Serialize, Deserialize)]
pub struct ModelMapDto {
    pub mappings: Vec<ModelMappingDto>,
    pub models_merge: bool,
}

#[derive(Serialize)]
pub struct ModelMapTemplateDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub client_tool: Option<ToolKind>,
    pub rule_count: usize,
}

#[derive(Serialize)]
pub struct TemplatePreviewDto {
    pub rules: Vec<xfade_core::model_map_templates::ResolvedTemplateRule>,
    pub discovered_models: Vec<String>,
    pub probe_error: Option<String>,
}

#[derive(Serialize)]
pub struct TemplateSyncDto {
    pub source_url: String,
    pub source_kind: xfade_core::model_map_templates::TemplateSyncSource,
    pub templates_updated: usize,
    pub models_inspected: usize,
    pub output_path: String,
}

#[derive(Serialize)]
pub struct ModelMapProfileDto {
    pub name: String,
    pub description: String,
    pub rule_count: usize,
    pub is_active: bool,
    pub updated_at: String,
}

/// Deserialize a JSON field where omission means `None` (leave unchanged),
/// explicit `null` means `Some(None)` (reset to default), and a value means `Some(Some(v))`.
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Global config, as exposed to the frontend (`api_key` is masked).
#[derive(Serialize)]
pub struct ConfigDto {
    pub secrets: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api: Option<String>,
    /// Masked hint of the stored global API key (`Some("sk-…abcd")`) or `None` when unset.
    pub api_key: Option<String>,
    pub keychain_allow_all: bool,
    pub require_client_token: bool,
    pub ttft_timeout_secs: Option<u64>,
    pub idle_timeout_secs: Option<u64>,
}

/// Home-screen tool tab state (resolved without reading secret backends).
#[derive(Serialize)]
pub struct ToolTabsDto {
    pub visible_tools: Option<Vec<String>>,
    pub resolved_visible_tools: Vec<ToolKind>,
    pub default_tool: ToolKind,
}

/// Frontend → backend config update. `None` leaves a field unchanged; an empty
/// string (`""`) clears the corresponding `base_url`/`model`/`api` field.
/// `api_key`: `None` = unchanged, `Some("")` = unchanged, `Some(value)` = set.
/// `ttft_timeout_secs` / `idle_timeout_secs`: omitted = unchanged, `null` = reset to default, number = set.
#[derive(Deserialize, Default)]
pub struct ConfigInput {
    pub secrets: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api: Option<String>,
    pub api_key: Option<String>,
    pub keychain_allow_all: Option<bool>,
    pub require_client_token: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub ttft_timeout_secs: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub idle_timeout_secs: Option<Option<u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelCandidateSource {
    Catalog,
    History,
    Configured,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCandidateDto {
    pub id: String,
    pub source: ModelCandidateSource,
    pub context_window: Option<u32>,
}

// Pass through core types that already derive Serialize: Provider / ToolKind / StatsRow / RequestLog / StatsGroupBy
// (used directly as command return values / arguments in commands.rs)
