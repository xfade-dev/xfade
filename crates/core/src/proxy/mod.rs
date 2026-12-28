pub mod cache_injector;
pub mod circuit_breaker;
pub mod convert;
pub mod convert_gemini;
pub mod extra_fields_rectifier;
pub mod forward;
pub mod pricing;
pub mod pricing_sync;
pub mod robustness;
mod sse_frame;
#[cfg(test)]
pub mod testsupport;
pub mod thinking_rectifier;
pub mod usage;

mod auth;
pub mod status;

pub use auth::{ClientIdentity, ProfileOverride};
pub use circuit_breaker::{CircuitBreaker, CircuitBreakerConfig, CircuitState};
pub use pricing_sync::{sync_pricing_catalog, SyncStats, DEFAULT_OPENROUTER_MODELS_URL};

use crate::error::Result;
use crate::service::Core;
use crate::store::tokens::TokenManager;
use axum::{
    extract::DefaultBodyLimit,
    routing::{get, post},
    Router,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;

pub const FAIL_THRESHOLD: u32 = 5;
pub const COOLDOWN_SECS: u64 = 15;

/// Canonical circuit-breaker key scoped by `(tool, provider_id)` so two tools
/// sharing the same provider name (e.g. `claude/devops` and `pi/devops`) do
/// not share circuit state.
pub fn circuit_key(tool: crate::models::ToolKind, id: &str) -> String {
    format!("{}/{id}", tool.as_str())
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Circuit {
    pub fails: u32,
    /// Unix timestamp (seconds) when the cooldown period ends. 0 means no cooldown.
    pub cooldown_until_secs: i64,
}

impl Circuit {
    pub fn is_open(&self, now_secs: i64) -> bool {
        self.cooldown_until_secs > 0 && now_secs < self.cooldown_until_secs
    }
}

pub struct ProxyService {
    pub core: Core,
    pub token_manager: Arc<TokenManager>,
    pub client: reqwest::Client,
    pub circuit_breaker: Arc<CircuitBreaker>,
    pub timeouts: robustness::TimeoutConfig,
    pub auth_token: Option<String>,
    /// When true (and no static `auth_token` matches), requests without a valid
    /// per-tool client token are rejected with 401.
    pub require_client_token: bool,
    pub host: String,
    pub port: u16,
    /// Max time from shutdown signal to forced exit (incl. flush). Tests may shorten.
    pub drain_budget: std::time::Duration,
    /// When set, `routing_state()` returns a frozen single-provider snapshot
    /// (used by `xfade <tool>` in-process temp gateways).
    instant_route: Option<crate::models::Provider>,
    /// In-memory secrets that shadow the vault for this process only.
    secret_overrides: HashMap<String, String>,
    /// Static-order planner (Smart Fader off).
    pub default_router: Arc<dyn crate::router::Router>,
    /// Intent-aware tiered planner (Smart Fader on).
    pub smart_router: Arc<dyn crate::router::Router>,
    /// TTL snapshot of per-provider health (error rate / latency) so the
    /// Smart Fader doesn't run a GROUP BY on every request.
    health_cache: Mutex<HealthSnapshot>,
    /// In-memory snapshot of all routing tables and proxy toggles, invalidated
    /// via `(PRAGMA data_version, Database::routing_gen())`.
    routing_cache: std::sync::RwLock<Arc<crate::router::state::RoutingState>>,
    /// Cross-request session stickiness for `MatrixAuthoritative` routing.
    pub context_hold: Mutex<crate::router::execution::ContextHold>,
}

/// Window for health aggregation and how long a snapshot stays fresh.
const HEALTH_WINDOW_SECS: i64 = 3600;
const HEALTH_TTL: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Default)]
struct HealthSnapshot {
    refreshed_at: Option<std::time::Instant>,
    signals: HashMap<String, crate::router::HealthSignal>,
}

impl HealthSnapshot {
    fn get(&self, id: &str) -> Option<crate::router::HealthSignal> {
        self.signals.get(id).copied()
    }

    fn is_fresh(&self) -> bool {
        self.refreshed_at
            .is_some_and(|at| at.elapsed() < HEALTH_TTL)
    }
}

impl ProxyService {
    pub fn new(core: Core) -> Self {
        let circuit_breaker = Arc::new(CircuitBreaker::default());
        // Restore persisted circuit state from database on startup without
        // resetting opened_at (which would extend the cooldown).
        if let Ok(circuits) = core.db().load_circuits() {
            let now = now_secs();
            let timeout = circuit_breaker.config().timeout_seconds as i64;
            for (id, c) in circuits {
                if c.is_open(now) {
                    let opened_at = c.cooldown_until_secs - timeout;
                    circuit_breaker.restore_open(&id, c.fails.max(FAIL_THRESHOLD), opened_at);
                } else {
                    let _ = core.db().delete_circuit(&id);
                }
            }
        }
        let cfg = core.config();
        let require_client_token = cfg.require_client_token;
        let timeouts = robustness::TimeoutConfig::from_config(&cfg);
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(timeouts.connect_timeout)
            .pool_max_idle_per_host(4)
            .build()
            .expect("reqwest Client::builder should not fail");
        let token_manager = Arc::new(TokenManager::new(Arc::new(core.db().clone())));
        let initial_state = Arc::new(
            crate::router::state::RoutingState::load(core.db()).unwrap_or_else(|e| {
                eprintln!(
                    "[xfade] warning: RoutingState::load failed on ProxyService::new ({e}); using empty fallback state"
                );
                crate::router::state::RoutingState::empty()
            }),
        );
        Self {
            core,
            token_manager,
            client,
            circuit_breaker,
            timeouts,
            auth_token: None,
            require_client_token,
            host: "127.0.0.1".to_string(),
            port: 0,
            drain_budget: router::DRAIN_BUDGET,
            instant_route: None,
            secret_overrides: HashMap::new(),
            default_router: Arc::new(crate::router::DefaultRouter),
            smart_router: Arc::new(crate::router::SmartRouter::default()),
            health_cache: Mutex::new(HealthSnapshot::default()),
            routing_cache: std::sync::RwLock::new(initial_state),
            context_hold: Mutex::new(crate::router::execution::ContextHold::default()),
        }
    }

    /// Return a consistent [`RoutingState`] snapshot, reloading only when
    /// `(PRAGMA data_version, Database::routing_gen())` changes (or when
    /// `XFADE_ROUTING_CACHE=0` is set for diagnostics).
    pub fn routing_state(&self) -> Arc<crate::router::state::RoutingState> {
        if let Some(pinned) = &self.instant_route {
            return Arc::new(pinned_routing_state(pinned));
        }
        let bypass = std::env::var_os("XFADE_ROUTING_CACHE").is_some_and(|v| v == "0");
        let cur_key = (
            self.core.db().data_version().unwrap_or(0),
            self.core.db().routing_gen(),
        );
        if !bypass {
            let guard = self.routing_cache.read().unwrap_or_else(|e| e.into_inner());
            if guard.generation == cur_key {
                return Arc::clone(&guard);
            }
        }
        let mut guard = self
            .routing_cache
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let recheck_key = (
            self.core.db().data_version().unwrap_or(0),
            self.core.db().routing_gen(),
        );
        if !bypass && guard.generation == recheck_key {
            return Arc::clone(&guard);
        }
        if let Ok(fresh) = crate::router::state::RoutingState::load(self.core.db()) {
            *guard = Arc::new(fresh);
        }
        Arc::clone(&guard)
    }

    /// Look up an upstream secret, preferring process-local overrides.
    pub fn resolve_secret(&self, key_ref: &str) -> Option<String> {
        if let Some(v) = self.secret_overrides.get(key_ref) {
            return Some(v.clone());
        }
        self.core.secrets().get(key_ref).ok()
    }

    /// Pick the active router from the cached routing snapshot.
    fn active_router(&self, smart_enabled: bool) -> &dyn crate::router::Router {
        if smart_enabled {
            &*self.smart_router
        } else {
            &*self.default_router
        }
    }

    /// Provider health for within-bucket ordering. Served from a 30s TTL
    /// snapshot so per-request cost is a map lookup, not a GROUP BY.
    fn health_signal(&self, id: &str) -> Option<crate::router::HealthSignal> {
        let mut snap = self.health_cache.lock().unwrap_or_else(|e| e.into_inner());
        if snap.is_fresh() {
            return snap.get(id);
        }
        // Expired (or first call): refresh once under the lock to prevent a
        // stampede of concurrent GROUP BY queries. Best-effort — on stats
        // failure keep the stale snapshot rather than failing the request path.
        let since = OffsetDateTime::now_utc()
            .checked_sub(time::Duration::seconds(HEALTH_WINDOW_SECS))
            .and_then(|t| {
                t.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
        if let Ok(rows) =
            self.core
                .db()
                .stats_since(&since, crate::store::db::StatsGroupBy::Provider, None)
        {
            snap.signals = rows
                .into_iter()
                .filter(|r| r.requests > 0)
                .map(|r| {
                    (
                        r.group,
                        crate::router::HealthSignal {
                            error_rate: r.errors as f64 / r.requests as f64,
                            avg_ms: r.avg_duration_ms,
                        },
                    )
                })
                .collect();
            snap.refreshed_at = Some(std::time::Instant::now());
        }
        snap.get(id)
    }

    pub fn with_host_port(mut self, host: impl Into<String>, port: u16) -> Self {
        self.host = host.into();
        self.port = port;
        self
    }

    pub fn with_require_client_token(mut self, required: bool) -> Self {
        self.require_client_token = required;
        self
    }

    pub fn with_auth_token(mut self, token: Option<String>) -> Self {
        // An empty token means "none", never "accept an empty credential".
        self.auth_token = token.filter(|t| !t.is_empty());
        self
    }

    pub fn with_circuit_breaker(mut self, cb: Arc<CircuitBreaker>) -> Self {
        self.circuit_breaker = cb;
        self
    }

    pub fn with_timeouts(mut self, timeouts: robustness::TimeoutConfig) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub fn with_drain_budget(mut self, budget: std::time::Duration) -> Self {
        self.drain_budget = budget;
        self
    }

    /// Pin this service to a single in-memory provider/route (no DB writes).
    pub fn with_instant_route(mut self, provider: crate::models::Provider) -> Self {
        self.instant_route = Some(provider);
        self
    }

    pub fn with_secret_override(
        mut self,
        key_ref: impl Into<String>,
        secret: impl Into<String>,
    ) -> Self {
        self.secret_overrides.insert(key_ref.into(), secret.into());
        self
    }

    pub fn circuit_open(&self, provider_id: &str) -> bool {
        match self.circuit_breaker.state(provider_id) {
            CircuitState::Closed | CircuitState::HalfOpen => false,
            CircuitState::Open => {
                if let Some(remaining) = self.circuit_breaker.remaining_cooldown_secs(provider_id) {
                    remaining > 0
                } else {
                    false
                }
            }
        }
    }

    pub fn record_success(&self, provider_id: &str) {
        // A persisted row only exists if this provider failed recently, so the
        // steady state (all healthy) must not queue a DELETE per request.
        let may_be_persisted = self.circuit_breaker.failure_count(provider_id) > 0
            || self.circuit_breaker.state(provider_id) != CircuitState::Closed;
        self.circuit_breaker.record_success(provider_id);
        if may_be_persisted && self.circuit_breaker.state(provider_id) == CircuitState::Closed {
            let id = provider_id.to_string();
            self.core.db().write_behind(move |db| {
                let _ = db.delete_circuit(&id);
            });
        }
    }

    pub fn record_failure(&self, provider_id: &str) {
        Self::record_failure_static(&self.circuit_breaker, self.core.db(), provider_id);
    }

    pub fn record_failure_static(
        circuit_breaker: &CircuitBreaker,
        db: &crate::store::db::Database,
        provider_id: &str,
    ) {
        circuit_breaker.record_failure(provider_id);
        let fails = circuit_breaker.failure_count(provider_id);
        let cooldown_remaining = circuit_breaker
            .remaining_cooldown_secs(provider_id)
            .unwrap_or(0);
        let cooldown_until_secs = if cooldown_remaining > 0 {
            now_secs() + cooldown_remaining as i64
        } else {
            0
        };
        let c = Circuit {
            fails,
            cooldown_until_secs,
        };
        let id = provider_id.to_string();
        db.write_behind(move |db| {
            let _ = db.save_circuit(&id, &c);
        });
    }
}

fn pinned_routing_state(provider: &crate::models::Provider) -> crate::router::state::RoutingState {
    use crate::router::state::RoutingState;
    use crate::store::db::RoutesConfig;
    use std::collections::{BTreeMap, HashMap, HashSet};

    let model_override = provider
        .extra
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let routes: RoutesConfig = (
        vec![provider.id.clone()],
        model_override,
        provider.protocol.as_str().to_string(),
    );
    let mut tool_routes = HashMap::new();
    tool_routes.insert(provider.tool.as_str().to_string(), routes.clone());
    RoutingState {
        // Sentinel generation: never treated as equal to a DB reload key.
        generation: (i64::MAX, u64::MAX),
        tier_routes: HashMap::new(),
        overrides: HashMap::new(),
        catalog: HashSet::new(),
        providers: vec![provider.clone()],
        tool_routes,
        global_routes: Some(routes),
        route_models: BTreeMap::new(),
        legacy_model_mappings: BTreeMap::new(),
        model_routes: BTreeMap::new(),
        profiles: HashMap::new(),
        smart_enabled: false,
        failover_4xx: false,
        models_merge: false,
        routing_v2_exec: false,
    }
}

mod router;

#[cfg(test)]
mod tests;
