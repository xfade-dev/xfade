use crate::error::{CoreError, Result};
use crate::models::{ModelMapProfile, Provider, ToolKind};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// A single request log row (all numeric fields are i64).
#[derive(Debug, Default, serde::Serialize)]
pub struct RequestLog {
    pub ts: String,
    pub endpoint: String,
    pub model: Option<String>,
    pub provider_id: String,
    /// Tool the provider belongs to (provider ids can collide across tools).
    pub tool: String,
    pub status: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_prompt_tokens: i64,
    pub cache_write_tokens: i64,
    pub duration_ms: i64,
    pub error: Option<String>,
    /// Session this request belongs to (see `crate::sessions`); NULL for
    /// pre-V2 rows and non-conversation endpoints (model listings).
    pub session_id: Option<String>,
    /// Estimated cost in USD micro-dollars ($1.00 = 1,000,000 micros).
    pub cost_usd_micros: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_match_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_layer: Option<String>,
}

/// A session row — the aggregated, eviction-isolated counterpart of
/// `request_logs` (which caps at `MAX_REQUEST_LOG_ROWS`): sessions survive
/// request-log eviction so the unified session view keeps long history.
#[derive(Debug, serde::Serialize)]
pub struct SessionRow {
    pub id: String,
    pub tool: String,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// running | ok | error
    pub status: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// Cost is computed later (V2.5 per-model pricing); the column is
    /// forward-compatible and stays 0 for now.
    pub cost_usd_micros: i64,
    /// Privacy-bounded preview of the conversation opener (truncated by the
    /// writer). Full prompt text is never stored.
    pub first_prompt: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct AuditLog {
    pub id: i64,
    pub ts: u64,
    pub client_tool: String,
    pub client_token_id: String,
    pub provider_id: String,
    pub upstream_domain: String,
    pub upstream_model: String,
    pub key_ref: String,
    pub status_code: u16,
    pub duration_ms: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub failover_path: Option<String>,
}

/// Row in `tier_routes`: `(tool, tier, provider_id)` -> `upstream_model`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct TierRouteRow {
    pub tool: String,
    pub tier: crate::model_alias::Tier,
    pub provider_id: String,
    pub upstream_model: String,
    pub priority: Option<i32>,
    pub weight: Option<u32>,
    pub source: crate::model_alias::RouteSource,
    pub updated_at: i64,
}

/// Row in `model_overrides`: `(tool, client_model, provider_id)` -> `upstream_model`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ModelOverrideRow {
    pub tool: String,
    pub client_model: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub priority: Option<i32>,
    pub source: crate::model_alias::RouteSource,
    pub updated_at: i64,
}

/// Model metadata discovered from a provider's `/v1/models` catalog.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ModelCatalogEntry {
    pub id: String,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<crate::model_capability::ReasoningCapability>,
}

/// Row in `provider_catalog`: persisted `/v1/models` probe entry.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProviderCatalogRow {
    pub provider_id: String,
    pub model_id: String,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub capabilities: Option<String>,
    pub fetched_at: i64,
}

/// Row in `route_snapshots`: preset, undo, or migration backup snapshot.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct RouteSnapshotRow {
    pub id: String,
    pub kind: String,
    pub tool: String,
    pub name: String,
    pub plan_json: String,
    pub created_at: i64,
}

/// Aggregated unmatched model summary from recent `request_logs`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct UnmatchedModelSummary {
    pub model: String,
    pub count: u64,
}

/// A model/route switch recorded on the session timeline. `session_id` is
/// NULL at switch time (a config-level switch has no request context) and is
/// backfilled by the forward pipeline from the next matching request.
#[derive(Debug, serde::Serialize, Clone, PartialEq, Eq)]
pub struct HandoverRow {
    pub id: i64,
    pub tool: String,
    pub session_id: Option<String>,
    pub from_model: Option<String>,
    pub to_model: Option<String>,
    pub ts: String,
    pub injected: bool,
    pub injected_at: Option<String>,
}

/// A dynamic pricing entry loaded from OpenRouter sync or configured by the user.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DynamicPriceRow {
    pub model_pattern: String,
    pub input_micros_per_m: i64,
    pub output_micros_per_m: i64,
    pub cache_read_micros_per_m: i64,
    pub cache_write_micros_per_m: i64,
    pub source: String, // "synced" or "custom"
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EgressPolicy {
    Registered,
    Unrestricted,
}

impl std::fmt::Display for EgressPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Registered => write!(f, "registered"),
            Self::Unrestricted => write!(f, "unrestricted"),
        }
    }
}

impl std::str::FromStr for EgressPolicy {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "registered" => Ok(EgressPolicy::Registered),
            "unrestricted" | "all" => Ok(EgressPolicy::Unrestricted),
            other => Err(format!(
                "unknown egress policy '{other}', expected 'registered' or 'unrestricted'"
            )),
        }
    }
}

/// Normalizes domain name by stripping protocol, path, port, and trailing slashes.
pub fn normalize_domain(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return String::new();
    }
    let bare = s.trim_matches(|c| c == '[' || c == ']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return ip.to_string().to_lowercase();
    }
    let url_candidate = if !s.starts_with("http://") && !s.starts_with("https://") {
        format!("http://{s}")
    } else {
        s.to_string()
    };
    if let Ok(url) = reqwest::Url::parse(&url_candidate) {
        if let Some(host) = url.host_str() {
            return host.trim_matches(|c| c == '[' || c == ']').to_lowercase();
        }
    }
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let s = s.split('/').next().unwrap_or(s);
    if s.starts_with('[') {
        if let Some(end) = s.find(']') {
            return s[1..end].trim().to_lowercase();
        }
    }
    let s = s.split(':').next().unwrap_or(s);
    s.trim().to_lowercase()
}

/// Stats aggregation dimension.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum StatsGroupBy {
    Provider,
    Model,
    /// Group request logs by their session (`(detached)` when NULL).
    Session,
}

/// A single aggregated stats row.
#[derive(Debug, Default, serde::Serialize)]
pub struct StatsRow {
    pub group: String,
    pub requests: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_prompt_tokens: i64,
    pub cache_write_tokens: i64,
    pub cost_usd_micros: i64,
    pub errors: i64,
    pub avg_duration_ms: i64,
}

/// Max request log rows to retain (older rows are evicted on each insert once exceeded).
pub const MAX_REQUEST_LOG_ROWS: usize = 10_000;

/// Sessions older than this are evicted when a new session is inserted.
pub const SESSION_RETENTION_DAYS: i64 = 90;
/// Hard cap on session rows (oldest evicted beyond the cap).
pub const MAX_SESSION_ROWS: i64 = 50_000;

#[derive(Clone)]
pub struct Database {
    conn: std::sync::Arc<Mutex<Connection>>,
    routing_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Background queue for best-effort writes (see `writer.rs`).
    writer: std::sync::Arc<writer::WriteBehind>,
}

/// Proxy route config: primary→fallback route list, model override, target protocol.
pub type RoutesConfig = (Vec<String>, Option<String>, String);

/// Where a model exposed by the aggregated `/v1/models` catalog actually lives.
/// `upstream_model` is stored explicitly so a client-selected id never needs to
/// be guessed back from a `<route>/` prefix (a raw id may legitimately start
/// with `<route>/`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelRoute {
    pub route_id: String,
    pub upstream_model: String,
}

/// Exposed model id → owning route. Rebuilt on each aggregated `/v1/models`.
pub type ModelRoutes = BTreeMap<String, ModelRoute>;

pub type ClientTokenRow = (String, String, u64, Option<u64>);

pub use crate::models::{ModelMappings, ProviderModelMap};

impl Database {
    /// Get the lock-protected connection, handling poison errors (recover and log a warning on poison).
    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| {
            // Mutex poison: some thread holding the lock panicked. Recover the lock
            // and keep using it — the connection may still be consistent (SQLite has
            // built-in ACID protection).
            eprintln!("[xfade] WARNING: database mutex was poisoned, recovering");
            e.into_inner()
        })
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        // WAL mode: enables concurrent reads and reduces lock contention.
        // busy_timeout: the daemon (serve) and CLI (use/sessions) are separate
        // processes writing to the same SQLite file — without a wait, writers
        // collide with immediate SQLITE_BUSY errors.
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;",
        )?;
        let db = Self::from_connection(conn);
        db.migrate()?;
        Ok(db)
    }

    fn from_connection(conn: Connection) -> Self {
        Self {
            conn: std::sync::Arc::new(Mutex::new(conn)),
            routing_gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            writer: std::sync::Arc::new(writer::WriteBehind::default()),
        }
    }

    pub fn open_in_dir(dir: &Path) -> Result<Self> {
        Self::open(&dir.join("xfade.db"))
    }

    pub fn open_memory() -> Result<Self> {
        let db = Self::from_connection(Connection::open_in_memory()?);
        db.migrate()?;
        Ok(db)
    }

    pub fn routing_gen(&self) -> u64 {
        self.routing_gen.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn bump_routing_gen(&self) {
        self.routing_gen
            .fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    pub fn data_version(&self) -> Result<i64> {
        let v: i64 = self
            .conn()
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(v)
    }
}

mod catalog;
mod circuits;
mod egress;
mod logs_stats;
mod mappings;
mod overrides;
mod pricing;
mod providers;
mod proxy_state;
mod repo_maps;
mod routes;
mod schema_migrations;
mod sessions;
mod snapshots;
mod tier_routes;
mod tokens;
mod writer;

pub use snapshots::{TxOverrideOp, TxTierOp};

#[cfg(test)]
mod tests;
