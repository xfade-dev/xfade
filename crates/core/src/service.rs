use crate::adapters::{adapter_for, ToolAdapter};
use crate::backup::{backup_file, list_backups, restore};
use crate::error::{CoreError, Result};
use crate::models::{Provider, ProviderProtocol, ToolKind};
use crate::store::config::{Config, SecretsBackend, GLOBAL_API_KEY_REF};
use crate::store::db::Database;
use crate::store::secrets::{FileStore, KeyringStore, SecretStore, VaultStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Shared input for creating providers from interactive application surfaces.
///
/// Missing values use the global configuration as creation-time defaults.
/// `official` always wins over a global `base_url` and also skips the global
/// model/api defaults, which only make sense for third-party endpoints.
#[derive(Debug, Clone)]
pub struct AddProviderInput {
    pub id: String,
    pub tool: ToolKind,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub protocol: Option<ProviderProtocol>,
    pub extra: serde_json::Value,
    pub official: bool,
    /// When false, an existing `(tool, id)` is an error instead of being
    /// silently replaced (which would drop its key, extras and live config).
    /// The CLI keeps the historical upsert behavior by passing true.
    pub overwrite: bool,
}

/// Resolve the secrets backend: the env var overrides the global config file,
/// which overrides the default (keyring).
fn resolve_secrets_backend(data_dir: &Path) -> Result<SecretsBackend> {
    if let Ok(v) = std::env::var("XFADE_SECRETS") {
        return v.parse().map_err(|e: String| CoreError::ConfigParse {
            path: "XFADE_SECRETS".into(),
            msg: e,
        });
    }
    Ok(Config::load(data_dir).secrets)
}

#[derive(Clone)]
pub struct Core {
    db: Database,
    secrets: Arc<dyn SecretStore>,
    home: PathBuf,
    data_dir: PathBuf,
    /// Secrets backend this instance actually resolved at construction
    /// (`XFADE_SECRETS` > `config.json` > default). `None` when the store was
    /// injected via `with_paths`, where no backend was resolved.
    active_secrets: Option<SecretsBackend>,
}

/// Per-provider outcome from [`Core::refresh_provider_catalog`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProviderCatalogStatus {
    pub provider_id: String,
    pub models_count: usize,
    pub error: Option<String>,
}

/// Diff entry produced by [`Core::route_exec_diff`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ExecDiffEntry {
    pub tool: String,
    pub model: String,
    pub legacy: Vec<String>,
    pub v2: Vec<String>,
}

/// Runtime daemon circuit state snapshot for offline/online `explain` and `route list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeSnapshot {
    pub open_circuit_keys: std::collections::HashSet<String>,
}

impl RuntimeSnapshot {
    pub fn open_circuits_for_tool(&self, tool: &str) -> std::collections::HashSet<String> {
        let canon = Core::canonical_tool_str(tool);
        let mut out = std::collections::HashSet::new();
        for key in &self.open_circuit_keys {
            if let Some((t, pid)) = key.split_once('/') {
                if Core::canonical_tool_str(t) == canon || canon == "*" {
                    out.insert(pid.to_string());
                }
            } else {
                // Legacy circuit key without `tool/` prefix
                out.insert(key.clone());
            }
        }
        out
    }
}

/// Structured summary returned by [`Core::refresh_provider_catalog`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct CatalogRefreshReport {
    pub total_models: usize,
    pub providers: Vec<ProviderCatalogStatus>,
}

impl Core {
    /// Test/embedding entry: explicitly set `home` (tool config root) and
    /// `data_dir` (self data root).
    pub fn with_paths(home: &Path, data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700));
        }
        let core = Self {
            db: Database::open(&data_dir.join("xfade.db"))?,
            secrets,
            home: home.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            active_secrets: None,
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let db_path = data_dir.join("xfade.db");
            if db_path.exists() {
                let _ = std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600));
            }
        }
        core.migrate_legacy_key_refs();
        Ok(core)
    }

    /// One-time migration of the legacy key_ref prefix (`agent-switch/` → `xfade/`):
    /// - Migrate the secret from the old key to the new key (KeyringStore crosses
    ///   service names; Mock/FileMock use key_ref as the key, so the default impl works).
    /// - Update `db.providers.key_ref` in sync.
    ///
    /// Best-effort and idempotent: a failed item is skipped (retried on next startup);
    /// providers whose key_ref lacks the legacy prefix are skipped. Providers without a
    /// secret (official / key never set) still get their key_ref format unified.
    fn migrate_legacy_key_refs(&self) {
        const LEGACY_PREFIX: &str = "agent-switch/";
        let Ok(providers) = self.db.list(None) else {
            return;
        };
        for p in providers {
            let Some(rest) = p.key_ref.strip_prefix(LEGACY_PREFIX) else {
                continue;
            };
            let new_ref = format!("xfade/{rest}");
            // The secret may already live under the new key (e.g. a prior half-finished
            // migration). In that case sync the DB key_ref directly and skip touching the
            // legacy service — reading the legacy service can trigger a keychain
            // authorization prompt that the user may cancel, which would otherwise leave
            // the DB stuck on the legacy prefix forever.
            match self.secrets.get(&new_ref) {
                Ok(_) => {
                    if let Err(e) = self.db.update_key_ref(p.tool, &p.id, &new_ref) {
                        eprintln!(
                            "[xfade] keyring migration: failed to update key_ref for {}/{}: {e}",
                            p.tool, p.id
                        );
                    }
                    continue;
                }
                Err(CoreError::SecretNotFound(_)) => {}
                Err(e) => {
                    eprintln!(
                        "[xfade] keyring migration: failed to probe new key {rest}: {e} (will retry on next startup)"
                    );
                    if matches!(e, CoreError::Keyring(_)) {
                        break;
                    }
                    continue;
                }
            }
            // New key has no secret yet; migrate from the legacy key (cross-service).
            // Only update the DB on success (or when the old key has no secret, Ok(false)).
            // On failure, keep the legacy prefix and retry on next startup — this avoids
            // the DB pointing at the new key while the secret is still stuck in the old
            // keyring, which would permanently skip that provider.
            match self.secrets.migrate_key(&p.key_ref, &new_ref) {
                Ok(_) => {
                    if let Err(e) = self.db.update_key_ref(p.tool, &p.id, &new_ref) {
                        eprintln!(
                            "[xfade] keyring migration: failed to update key_ref for {}/{}: {e}",
                            p.tool, p.id
                        );
                    }
                }
                Err(e) => {
                    eprintln!(
                        "[xfade] keyring migration: failed to migrate {rest}: {e} (will retry on next startup)"
                    );
                    if matches!(e, CoreError::Keyring(_)) {
                        break;
                    }
                }
            }
        }
    }

    /// Production entry: `home` = user home dir, `data_dir` = `~/.config/xfade`,
    /// single-master-key encrypted vault backed by the system keyring.
    pub fn for_current_user() -> Result<Self> {
        let home =
            dirs::home_dir().ok_or_else(|| CoreError::Keyring("cannot locate home dir".into()))?;
        let data = home.join(".config").join("xfade");
        let keyring = Arc::new(KeyringStore::new());
        Self::with_paths(
            &home,
            &data,
            Arc::new(VaultStore::new(data.join("vault.enc"), keyring)),
        )
    }

    /// Build a `Core` from environment variables, shared by CLI and GUI.
    /// - `HOME`: tool config root (required).
    /// - `XFADE_DATA_DIR`: self data dir, defaults to `$HOME/.config/xfade`.
    /// - Secret backend resolution (highest to lowest priority):
    ///   1. `XFADE_SECRETS` env (`file` | `keyring`),
    ///   2. `<data_dir>/config.json` `secrets` field (see `xfade config`),
    ///   3. default: system keyring (single master key + encrypted `vault.enc`).
    pub fn from_env() -> Result<Self> {
        let home = std::env::var("HOME").map_err(|_| CoreError::Keyring("HOME not set".into()))?;
        let home = Path::new(&home);
        let data = std::env::var_os("XFADE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config").join("xfade"));
        let backend = resolve_secrets_backend(&data)?;
        let secrets: Arc<dyn SecretStore> = if backend == SecretsBackend::File {
            Arc::new(FileStore::new(data.join("secrets.json")))
        } else {
            let cfg = Config::load(&data);
            let keyring = Arc::new(KeyringStore::with_allow_all_acl(cfg.keychain_allow_all));
            Arc::new(VaultStore::new(data.join("vault.enc"), keyring))
        };
        let mut core = Self::with_paths(home, &data, secrets)?;
        core.active_secrets = Some(backend);
        Ok(core)
    }

    /// The secrets backend this instance is really using, which can differ
    /// from `config.json` after `xfade config set secrets` (applies on restart)
    /// or when `XFADE_SECRETS` overrides it. `None` for injected stores.
    pub fn active_secrets_backend(&self) -> Option<SecretsBackend> {
        self.active_secrets
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn security_doctor(&self) -> Result<crate::security::SecurityDoctorReport> {
        crate::security::doctor::SecurityDoctor::new(self).check()
    }

    pub fn security_doctor_fix(&self) -> Result<Vec<String>> {
        crate::security::doctor::SecurityDoctor::new(self).fix()
    }

    pub fn trust_state(&self) -> Result<crate::security::TrustState> {
        let report = self.security_doctor()?;
        Ok(report.overall_trust)
    }

    pub fn recent_audit_logs(
        &self,
        limit: usize,
        tool: Option<ToolKind>,
    ) -> Result<Vec<crate::store::db::AuditLog>> {
        self.db.recent_audit_logs(limit, tool.map(|t| t.as_str()))
    }

    pub fn export_audit_logs(
        &self,
        since_ts: Option<u64>,
    ) -> Result<Vec<crate::store::db::AuditLog>> {
        self.db.export_audit_logs(since_ts)
    }

    pub fn get_egress_policy(&self) -> Result<crate::store::db::EgressPolicy> {
        self.db.get_egress_policy()
    }

    pub fn set_egress_policy(&self, policy: crate::store::db::EgressPolicy) -> Result<()> {
        self.db.set_egress_policy(policy)
    }

    pub fn add_egress_domain(&self, domain: &str) -> Result<()> {
        self.db.add_egress_domain(domain)
    }

    pub fn remove_egress_domain(&self, domain: &str) -> Result<bool> {
        self.db.remove_egress_domain(domain)
    }

    pub fn list_egress_domains(&self) -> Result<Vec<String>> {
        self.db.list_egress_domains()
    }

    pub fn is_domain_allowed(&self, domain: &str) -> Result<bool> {
        self.db.is_domain_allowed(domain)
    }

    fn adapter(&self, tool: ToolKind) -> Box<dyn ToolAdapter> {
        adapter_for(tool, &self.home)
    }

    pub fn add_provider(&self, mut provider: Provider, api_key: Option<&str>) -> Result<()> {
        if let Some(key) = api_key {
            self.secrets.set(&provider.key_ref, key)?;
        }
        provider.is_active = false;
        self.db.upsert(&provider)
    }

    /// Resolve the base URL a new provider gets: `official` forces `None`,
    /// otherwise a non-blank requested URL wins over the global default.
    /// Shared with callers that must know up front whether a key is needed.
    pub fn effective_base_url(&self, requested: Option<&str>, official: bool) -> Option<String> {
        if official {
            return None;
        }
        requested
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.config()
                    .base_url
                    .map(|u| u.trim().to_string())
                    .filter(|u| !u.is_empty())
            })
    }

    /// Create a provider using shared global-default rules.
    ///
    /// Global values are copied into the provider at creation time; existing
    /// providers do not dynamically inherit later global-config changes.
    pub fn add_provider_from_input(&self, input: AddProviderInput) -> Result<Provider> {
        let id = input.id.trim();
        if id.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "provider.id".into(),
                msg: "provider id cannot be empty".into(),
            });
        }
        if !input.overwrite && self.db.get(input.tool, id)?.is_some() {
            return Err(CoreError::ConfigParse {
                path: "provider.id".into(),
                msg: format!(
                    "{}/{id} already exists; edit it instead of adding it again",
                    input.tool
                ),
            });
        }

        let config = self.config();
        let base_url = self.effective_base_url(input.base_url.as_deref(), input.official);

        let mut extra = input.extra.as_object().cloned().unwrap_or_default();
        // Global model/api only apply to third-party endpoints; an official
        // login provider must not inherit them.
        if !input.official {
            let has_per_slot = extra.contains_key("opus_model")
                || extra.contains_key("sonnet_model")
                || extra.contains_key("haiku_model");
            if !extra.contains_key("model") && !has_per_slot {
                if let Some(model) = config.model.filter(|m| !m.trim().is_empty()) {
                    extra.insert("model".into(), serde_json::Value::String(model));
                }
            }
            if !extra.contains_key("api") {
                if let Some(api) = config.api.filter(|a| !a.trim().is_empty()) {
                    extra.insert("api".into(), serde_json::Value::String(api));
                }
            }
        }

        let api_key = if base_url.is_none() {
            None
        } else {
            input
                .api_key
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .or_else(|| self.global_api_key())
        };
        if base_url.is_some() && api_key.is_none() {
            return Err(CoreError::MissingApiKey(format!(
                "provider '{}/{}' needs an API key; enter one or set the global api_key",
                input.tool, id
            )));
        }

        let mut provider = Provider::new(id, input.tool, base_url);
        if let Some(protocol) = input.protocol {
            provider.protocol = protocol;
        }
        if !extra.is_empty() {
            provider.extra = serde_json::Value::Object(extra);
        }
        self.add_provider(provider.clone(), api_key.as_deref())?;
        Ok(provider)
    }

    /// Read the global API key (shared default for all tools), if set.
    pub fn global_api_key(&self) -> Option<String> {
        self.secrets.get(GLOBAL_API_KEY_REF).ok()
    }

    /// Set the global API key (shared default for all tools).
    pub fn set_global_api_key(&self, key: &str) -> Result<()> {
        self.secrets.set(GLOBAL_API_KEY_REF, key)
    }

    /// The global config (`<data_dir>/config.json`).
    pub fn config(&self) -> Config {
        Config::load(&self.data_dir)
    }

    /// Update global config fields and persist them.
    ///
    /// `None` leaves a field unchanged; `Some("")` clears it (sets `None`).
    /// The `secrets` backend change only affects newly-created `Core` instances
    /// (a running GUI/daemon keeps its already-resolved backend until restart).
    pub fn update_config(
        &self,
        secrets: Option<&str>,
        base_url: Option<&str>,
        model: Option<&str>,
        api: Option<&str>,
    ) -> Result<Config> {
        let mut cfg = self.config();
        if let Some(s) = secrets {
            cfg.secrets = s.parse().map_err(|e: String| CoreError::ConfigParse {
                path: "secrets".into(),
                msg: e,
            })?;
        }
        if let Some(u) = base_url {
            cfg.base_url = if u.is_empty() {
                None
            } else {
                Some(u.to_string())
            };
        }
        if let Some(m) = model {
            cfg.model = if m.is_empty() {
                None
            } else {
                Some(m.to_string())
            };
        }
        if let Some(a) = api {
            cfg.api = if a.is_empty() {
                None
            } else {
                Some(a.to_string())
            };
        }
        cfg.save(&self.data_dir)?;
        Ok(cfg)
    }

    /// Enable or disable the macOS "allow all applications" ACL for newly written
    /// Keychain entries.
    pub fn set_keychain_allow_all(&self, allow_all: bool) -> Result<Config> {
        let mut cfg = self.config();
        cfg.keychain_allow_all = allow_all;
        cfg.save(&self.data_dir)?;
        self.secrets.set_allow_all_acl(allow_all);
        Ok(cfg)
    }

    /// Set or reset the proxy TTFT (Time To First Token) timeout in seconds.
    /// `None` resets to the built-in default (90s). `Some(0)` is rejected.
    pub fn set_ttft_timeout_secs(&self, secs: Option<u64>) -> Result<Config> {
        if secs == Some(0) {
            return Err(CoreError::ConfigParse {
                path: "ttft_timeout_secs".into(),
                msg: "must be >= 1 second (or 'default' / empty to reset)".into(),
            });
        }
        let mut cfg = self.config();
        cfg.ttft_timeout_secs = secs;
        cfg.save(&self.data_dir)?;
        Ok(cfg)
    }

    /// Set or reset the proxy stream chunk-to-chunk idle timeout in seconds.
    /// `None` resets to the built-in default (60s). `Some(0)` is rejected.
    pub fn set_idle_timeout_secs(&self, secs: Option<u64>) -> Result<Config> {
        if secs == Some(0) {
            return Err(CoreError::ConfigParse {
                path: "idle_timeout_secs".into(),
                msg: "must be >= 1 second (or 'default' / empty to reset)".into(),
            });
        }
        let mut cfg = self.config();
        cfg.idle_timeout_secs = secs;
        cfg.save(&self.data_dir)?;
        Ok(cfg)
    }

    /// Edit a provider (when `key` is `Some`, also rotate the keyring secret).
    pub fn update_provider(&self, provider: &Provider, api_key: Option<&str>) -> Result<()> {
        if self.db.get(provider.tool, &provider.id)?.is_none() {
            return Err(CoreError::ProviderNotFound(format!(
                "{}/{}",
                provider.tool, provider.id
            )));
        }
        if let Some(key) = api_key {
            self.secrets.set(&provider.key_ref, key)?;
        }
        self.db.upsert(provider)
    }

    pub fn list(&self, tool: Option<ToolKind>) -> Result<Vec<Provider>> {
        self.db.list(tool)
    }

    pub fn current(&self, tool: ToolKind) -> Result<Option<Provider>> {
        Ok(self.db.list(Some(tool))?.into_iter().find(|p| p.is_active))
    }

    /// Whether the tool's active provider was configured in direct mode (rather than gateway proxy mode).
    pub fn is_direct(&self, tool: ToolKind) -> Result<bool> {
        let current = self.current(tool)?;
        if let Some(p) = current {
            if p.is_official() {
                return Ok(false);
            }
            return self.db.is_tool_direct(tool.as_str());
        }
        Ok(false)
    }

    pub fn remove(&self, tool: ToolKind, id: &str) -> Result<()> {
        let p = self
            .db
            .get(tool, id)?
            .ok_or_else(|| CoreError::ProviderNotFound(format!("{tool}/{id}")))?;
        if p.is_active {
            return Err(CoreError::ActiveProviderRemoval(format!("{tool}/{id}")));
        }
        self.secrets.delete(&p.key_ref)?;
        self.db.delete(tool, id)
    }

    /// Switch provider: backup → write tool config → mark active.
    /// When `direct` is false (the default), routes via the local loopback gateway with a dedicated
    /// client token and ensures the gateway daemon is running, eliminating raw keys from client configs.
    /// When `direct` is true, writes the raw upstream API key directly into the tool config on disk.
    pub fn use_provider(&self, tool: ToolKind, id: &str, direct: bool) -> Result<()> {
        self.ensure_imported(tool)?;
        let previous = self.current(tool)?;
        let p = self
            .db
            .get(tool, id)?
            .ok_or_else(|| CoreError::ProviderNotFound(format!("{tool}/{id}")))?;

        let adapter = self.adapter(tool);
        let backup_dir = self.data_dir.join("backups").join(tool.as_str());
        let mut backed_up = Vec::new();
        for path in adapter.config_paths() {
            if let Some(backup_path) = backup_file(&path, &backup_dir)? {
                backed_up.push((path, backup_path));
            }
        }

        let p = self.patch_official_removal(tool, p)?;
        let p = self.patch_original_capture(tool, p)?;

        if p.is_official() {
            if let Err(e) = adapter.apply(&p, None) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }
        } else if direct {
            let key = self.secrets.get(&p.key_ref)?;
            if let Err(e) = adapter.apply(&p, Some(&key)) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }
            let _ = self.db.set_tool_routes(tool.as_str(), &[], None, "chat");
        } else {
            let port = crate::daemon::read(&self.data_dir)
                .map(|cfg| cfg.port)
                .unwrap_or(24860);

            if let Err(e) = crate::daemon_spawner::ensure_gateway_running(port) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }

            let tm = crate::store::tokens::TokenManager::new(Arc::new(self.db.clone()));
            let local_token = tm.get_or_create(tool)?;

            if let Err(e) = adapter.apply_gateway(&p, &local_token, port) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }

            self.db
                .set_tool_routes(tool.as_str(), &[id.to_string()], None, "chat")?;
        }

        self.db.set_active(tool, id)?;
        // Session timeline: record the config-level switch. The handover row's
        // session_id stays NULL — the proxy pipeline backfills it from the next
        // matching request (see sessions::record_outcome). Best-effort.
        let from = previous.as_ref().map(switch_label);
        let to = switch_label(&p);
        if from.as_deref() != Some(to.as_str()) {
            let _ = crate::sessions::record_handover(
                &self.db,
                tool.as_str(),
                from.as_deref(),
                Some(&to),
            );
        }
        Ok(())
    }

    fn rollback_backups(backed_up: &[(PathBuf, PathBuf)]) {
        for (target, backup) in backed_up {
            let _ = std::fs::copy(backup, target);
        }
    }

    /// When switching OpenCode back to official, write the current active custom
    /// provider id into `extra.remove_provider`.
    fn patch_official_removal(&self, tool: ToolKind, mut p: Provider) -> Result<Provider> {
        if tool == ToolKind::OpenCode && p.is_official() {
            if let Some(cur) = self.current(tool)? {
                if !cur.is_official() {
                    p.extra = serde_json::json!({ "remove_provider": cur.id });
                }
            }
        }
        Ok(p)
    }

    /// Populate the `_original_*` fields before `apply`, so adapters can restore
    /// the original config when switching back to official (OMP/Pi:
    /// `_original_default_provider`; Codex: `_original_model` /
    /// `_original_context_window`; Cline: `_original_last_used_provider`).
    ///
    /// Flow:
    /// - **Switch to third-party**: for every `_original_*` key missing from
    ///   `p.extra`, inherit it from the current active third-party provider first
    ///   (so a rapid A→B switch doesn't lose the earliest original value); if
    ///   still missing, call `adapter.capture_original_state()` to read the live
    ///   config now. Once obtained, write into `p.extra` and `upsert` to persist,
    ///   so a later switch to official can read it.
    /// - **Switch to official**: inherit every `_original_*` key from the current
    ///   active third-party provider (not persisted; used immediately).
    ///
    /// For claude_code/opencode: `capture_original_state` returns `None` by
    /// default and the active provider never carries these fields, so both
    /// branches are no-ops.
    fn patch_original_capture(&self, tool: ToolKind, mut p: Provider) -> Result<Provider> {
        if !p.is_official() {
            // Switch to third-party: inherit from the current active
            // third-party provider first, then from the live config.
            let mut captured = self
                .current(tool)?
                .filter(|c| !c.is_official())
                .and_then(|c| original_state_keys(&c.extra))
                .unwrap_or_default();
            if captured.is_empty() {
                captured = self
                    .adapter(tool)
                    .capture_original_state()?
                    .and_then(|v| original_state_keys(&v))
                    .unwrap_or_default();
            }
            if !captured.is_empty() {
                let mut extra = p.extra.as_object().cloned().unwrap_or_default();
                let changed = merge_missing(&mut extra, &captured);
                p.extra = serde_json::Value::Object(extra);
                if changed {
                    self.db.upsert(&p)?; // persist so a later switch to official can read it
                }
            }
        } else {
            // Switch to official: read the original values from the current
            // active third-party provider (not persisted; used immediately).
            if let Some(cur) = self.current(tool)? {
                if !cur.is_official() {
                    if let Some(orig) = original_state_keys(&cur.extra) {
                        let mut extra = p.extra.as_object().cloned().unwrap_or_default();
                        merge_missing(&mut extra, &orig);
                        p.extra = serde_json::Value::Object(extra);
                    }
                }
            }
        }
        Ok(p)
    }

    /// Before the first switch: if the tool has no `imported` snapshot, capture the
    /// current live config as the `imported` snapshot.
    pub fn ensure_imported(&self, tool: ToolKind) -> Result<()> {
        if self.db.get(tool, "imported")?.is_some() {
            return Ok(());
        }
        if let Some((p, key)) = self.adapter(tool).read_current()? {
            if let Some(k) = key.as_deref() {
                self.secrets.set(&p.key_ref, k)?;
            }
            self.db.upsert(&p)?;
        }
        Ok(())
    }

    /// Manual import: overwrite-update the `imported` snapshot.
    pub fn import(&self, tool: ToolKind) -> Result<Option<Provider>> {
        match self.adapter(tool).read_current()? {
            Some((p, key)) => {
                if let Some(k) = key.as_deref() {
                    self.secrets.set(&p.key_ref, k)?;
                }
                self.db.upsert(&p)?;
                Ok(Some(p))
            }
            None => Ok(None),
        }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn db_arc(&self) -> Arc<Database> {
        Arc::new(self.db.clone())
    }

    fn canonical_tool_str(tool: &str) -> &str {
        match tool.trim() {
            "claude-code" => "claude",
            "open-code" => "opencode",
            "oh-my-pi" => "omp",
            "open-claw" => "openclaw",
            other => other,
        }
    }

    fn tool_provider_order(&self, tool: &str) -> Result<Vec<String>> {
        let canon = Self::canonical_tool_str(tool);
        let mut order = Vec::new();
        if let Ok(Some(tr)) = self.db.get_tool_routes(canon) {
            order.extend(tr.0);
        } else if let Ok(Some(pr)) = self.db.get_routes() {
            order.extend(pr.0);
        }
        for p in self.list(None)? {
            if (canon == "*" || p.tool.as_str() == canon) && !order.contains(&p.id) {
                order.push(p.id);
            }
        }
        Ok(order)
    }

    fn providers_for_tool(&self, tool: &str) -> Result<Vec<Provider>> {
        let canon = Self::canonical_tool_str(tool);
        let parsed = ToolKind::ALL.into_iter().find(|k| k.as_str() == canon);
        self.list(parsed)
    }

    pub fn get_routing_matrix(
        &self,
        tool: &str,
        runtime: Option<&RuntimeSnapshot>,
    ) -> Result<crate::router::plan::RoutingMatrixView> {
        let canon = Self::canonical_tool_str(tool);
        let order = self.tool_provider_order(canon)?;
        let open_circuits = runtime.map(|rt| rt.open_circuits_for_tool(canon));
        crate::router::plan::build_routing_matrix_view(
            &self.db_arc(),
            canon,
            order,
            open_circuits.as_ref(),
        )
    }

    pub fn explain_route(
        &self,
        tool: &str,
        raw_model: &str,
        runtime: Option<&RuntimeSnapshot>,
    ) -> Result<crate::router::execution::ExplainResult> {
        let canon = Self::canonical_tool_str(tool);
        let parsed_tool = ToolKind::ALL.into_iter().find(|k| k.as_str() == canon);
        let state = std::sync::Arc::new(crate::router::state::RoutingState::load(&self.db)?);
        let (routes, model_override, _target_protocol) = state
            .effective_routes_for_tool(parsed_tool)
            .cloned()
            .unwrap_or_default();
        let mut provider_map: std::collections::HashMap<(ToolKind, String), &Provider> =
            std::collections::HashMap::new();
        for p in &state.providers {
            provider_map.insert((p.tool, p.id.clone()), p);
        }
        let open_circuits = runtime.map(|rt| rt.open_circuits_for_tool(canon));
        let router: Box<dyn crate::router::decision::Router> = if state.smart_enabled {
            Box::new(crate::router::decision::SmartRouter::default())
        } else {
            Box::new(crate::router::decision::DefaultRouter)
        };
        let is_circuit_open_fn = |p: &Provider| {
            open_circuits
                .as_ref()
                .is_some_and(|set| set.contains(&p.id))
        };
        let health_fn = |_: &str| None;

        let exec_plan = crate::router::execution::build(crate::router::execution::ExecutionInput {
            state: &state,
            client_tool: parsed_tool,
            endpoint: "messages",
            raw_model: Some(raw_model),
            session_id: None,
            prompt_text: "",
            routes: &routes,
            route_models: &state.route_models,
            model_override: model_override.as_deref(),
            providers: &state.providers,
            provider_map: &provider_map,
            router: &*router,
            is_circuit_open: &is_circuit_open_fn,
            health_signal: &health_fn,
            open_circuits_for_resolver: open_circuits.clone(),
            context_hold: None,
            context_hold_window: std::time::Duration::from_secs(1800),
        });

        Ok(crate::router::execution::ExplainResult {
            mode: exec_plan.mode,
            entries: exec_plan.entries,
            excluded: exec_plan.excluded,
            resolved: exec_plan.resolved,
        })
    }

    pub fn routing_v2_exec_enabled(&self) -> Result<bool> {
        self.db.routing_v2_exec_enabled()
    }

    pub fn set_routing_v2_exec_enabled(&self, on: bool) -> Result<()> {
        self.db.set_routing_v2_exec_enabled(on)
    }

    pub fn get_tool_routes(&self, tool: &str) -> Result<Option<crate::store::db::RoutesConfig>> {
        let canon = Self::canonical_tool_str(tool);
        self.db.get_tool_routes(canon)
    }

    pub fn set_tool_routes(
        &self,
        tool: &str,
        routes: &[String],
        model_override: Option<&str>,
        target_protocol: &str,
    ) -> Result<()> {
        let canon = Self::canonical_tool_str(tool);
        self.db
            .set_tool_routes(canon, routes, model_override, target_protocol)
    }

    /// Compare Legacy vs v2 MatrixAuthoritative execution plans for distinct `(tool, model)`
    /// pairs seen in `request_logs` over the last `days`.
    pub fn route_exec_diff(
        &self,
        tool_filter: Option<&str>,
        days: u32,
    ) -> Result<Vec<ExecDiffEntry>> {
        let since = (time::OffsetDateTime::now_utc() - time::Duration::days(days as i64))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let logs = self.db.recent_request_logs(5000)?;
        let filter_canon = tool_filter.map(Self::canonical_tool_str);
        let mut pairs: std::collections::BTreeSet<(String, String)> =
            std::collections::BTreeSet::new();
        for l in logs {
            if l.ts < since {
                continue;
            }
            let Some(m) = l.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let t = Self::canonical_tool_str(&l.tool).to_string();
            if let Some(fc) = filter_canon {
                if t != fc {
                    continue;
                }
            }
            pairs.insert((t, m.to_string()));
        }

        let base_state = crate::router::state::RoutingState::load(&self.db)?;
        let mut legacy_val = base_state.clone();
        legacy_val.routing_v2_exec = false;
        let legacy_state = std::sync::Arc::new(legacy_val);
        let mut v2_val = base_state;
        v2_val.routing_v2_exec = true;
        let v2_state = std::sync::Arc::new(v2_val);

        let mut provider_map: std::collections::HashMap<(ToolKind, String), &Provider> =
            std::collections::HashMap::new();
        for p in &v2_state.providers {
            provider_map.insert((p.tool, p.id.clone()), p);
        }
        let router = crate::router::decision::DefaultRouter;
        let is_circuit_open_fn = |_: &Provider| false;
        let health_fn = |_: &str| None;

        let mut diffs = Vec::new();
        for (tool, model) in pairs {
            let parsed_tool = ToolKind::ALL.into_iter().find(|k| k.as_str() == tool);
            let (routes, model_override, _) = v2_state
                .effective_routes_for_tool(parsed_tool)
                .cloned()
                .unwrap_or_default();

            let legacy =
                crate::router::execution::build(crate::router::execution::ExecutionInput {
                    state: &legacy_state,
                    client_tool: parsed_tool,
                    endpoint: "messages",
                    raw_model: Some(&model),
                    session_id: None,
                    prompt_text: "",
                    routes: &routes,
                    route_models: &legacy_state.route_models,
                    model_override: model_override.as_deref(),
                    providers: &legacy_state.providers,
                    provider_map: &provider_map,
                    router: &router,
                    is_circuit_open: &is_circuit_open_fn,
                    health_signal: &health_fn,
                    open_circuits_for_resolver: Some(std::collections::HashSet::new()),
                    context_hold: None,
                    context_hold_window: std::time::Duration::from_secs(1800),
                });
            let v2 = crate::router::execution::build(crate::router::execution::ExecutionInput {
                state: &v2_state,
                client_tool: parsed_tool,
                endpoint: "messages",
                raw_model: Some(&model),
                session_id: None,
                prompt_text: "",
                routes: &routes,
                route_models: &v2_state.route_models,
                model_override: model_override.as_deref(),
                providers: &v2_state.providers,
                provider_map: &provider_map,
                router: &router,
                is_circuit_open: &is_circuit_open_fn,
                health_signal: &health_fn,
                open_circuits_for_resolver: Some(std::collections::HashSet::new()),
                context_hold: None,
                context_hold_window: std::time::Duration::from_secs(1800),
            });

            let legacy_seq: Vec<(String, Option<String>)> = legacy
                .entries
                .iter()
                .map(|e| (e.route_id.clone(), e.model_override.clone()))
                .collect();
            let v2_seq: Vec<(String, Option<String>)> = v2
                .entries
                .iter()
                .map(|e| (e.route_id.clone(), e.model_override.clone()))
                .collect();
            if legacy_seq != v2_seq {
                diffs.push(ExecDiffEntry {
                    tool,
                    model,
                    legacy: legacy_seq
                        .into_iter()
                        .map(|(p, m)| format!("{p}:{}", m.unwrap_or_else(|| "-".into())))
                        .collect(),
                    v2: v2_seq
                        .into_iter()
                        .map(|(p, m)| format!("{p}:{}", m.unwrap_or_else(|| "-".into())))
                        .collect(),
                });
            }
        }
        Ok(diffs)
    }

    /// Probe the running daemon's `/__xfade/status` endpoint to capture open circuits.
    /// Returns `None` if `daemon.json` is missing or the daemon is unreachable/unauthorized.
    pub fn runtime_snapshot(&self, timeout: std::time::Duration) -> Option<RuntimeSnapshot> {
        let cfg = crate::daemon::read(&self.data_dir)?;
        let token = cfg
            .auth_token
            .filter(|t| !t.is_empty())
            .or_else(|| {
                std::fs::read_to_string(crate::daemon::token_file_path(&self.data_dir)).ok()
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let status = crate::daemon_spawner::probe_status(cfg.port, token.as_deref(), timeout)?;
        let open_circuit_keys = status
            .circuits
            .into_iter()
            .filter(crate::proxy::status::circuit_dto_blocks_routing)
            .map(|c| c.provider_id)
            .collect();
        Some(RuntimeSnapshot { open_circuit_keys })
    }

    pub fn build_preset_plan(
        &self,
        preset_id: &str,
        tool: &str,
        replace: bool,
        replace_all: bool,
        target_provider: Option<&str>,
    ) -> Result<crate::router::plan::RoutePlan> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::build_preset_plan(
            &self.db,
            &providers,
            preset_id,
            canon,
            replace,
            replace_all,
            target_provider,
        )
    }

    pub fn suggest_route_plan(
        &self,
        tool: &str,
        strategy: crate::router::plan::SuggestStrategy,
    ) -> Result<crate::router::plan::RoutePlan> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::suggest_route_plan(&self.db, &providers, canon, strategy)
    }

    pub fn preview_route_plan(
        &self,
        plan: &crate::router::plan::RoutePlan,
        opts: &crate::router::plan::ApplyOptions,
    ) -> Result<crate::router::plan::PlanPreview> {
        let mut normalized = plan.clone();
        normalized.tool = Self::canonical_tool_str(&plan.tool).to_string();
        let providers = self.providers_for_tool(&normalized.tool)?;
        crate::router::plan::preview_route_plan(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            &normalized,
            opts,
        )
    }

    pub fn commit_route_plan(
        &self,
        plan: &crate::router::plan::RoutePlan,
        opts: &crate::router::plan::ApplyOptions,
    ) -> Result<crate::router::plan::CommitReceipt> {
        let mut normalized = plan.clone();
        normalized.tool = Self::canonical_tool_str(&plan.tool).to_string();
        let providers = self.providers_for_tool(&normalized.tool)?;
        crate::router::plan::commit_route_plan(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            &normalized,
            opts,
        )
    }

    pub fn undo_route_change(
        &self,
        tool: &str,
        snapshot_id: Option<&str>,
    ) -> Result<crate::router::plan::CommitReceipt> {
        let canon = Self::canonical_tool_str(tool);
        let providers = self.providers_for_tool(canon)?;
        crate::router::plan::undo_route_change(
            &self.db,
            &providers,
            &std::collections::HashSet::new(),
            canon,
            snapshot_id,
        )
    }

    pub async fn refresh_provider_catalog(
        &self,
        provider_id: Option<&str>,
    ) -> Result<CatalogRefreshReport> {
        let all = self.list(None)?;
        let filtered: Vec<Provider> = match provider_id {
            Some(pid) => all.into_iter().filter(|p| p.id == pid).collect(),
            None => all,
        };
        let targets = Self::unique_probe_targets(&filtered);
        let mut outcomes: std::collections::BTreeMap<String, Vec<std::result::Result<(), String>>> =
            std::collections::BTreeMap::new();
        for p in targets {
            let entry = outcomes.entry(p.id.clone()).or_default();
            match self.resolve_probe_params(p) {
                Ok((base_url, proto, key)) => {
                    match probe_models_http(
                        &base_url,
                        proto,
                        key.as_deref(),
                        std::time::Duration::from_secs(5),
                    )
                    .await
                    {
                        Ok(models) => {
                            self.db.upsert_provider_catalog_batch(&p.id, &models)?;
                            entry.push(Ok(()));
                        }
                        Err(e) => entry.push(Err(e.to_string())),
                    }
                }
                Err(e) => entry.push(Err(e.to_string())),
            }
        }
        let mut per_provider = std::collections::BTreeMap::new();
        for (id, results) in outcomes {
            let any_ok = results.iter().any(std::result::Result::is_ok);
            let unique_count = if any_ok {
                self.db.list_provider_catalog(Some(&id))?.len()
            } else {
                0
            };
            per_provider.insert(id, (unique_count, results));
        }
        Ok(Self::aggregate_catalog_status(per_provider))
    }

    pub fn secrets(&self) -> &dyn SecretStore {
        &*self.secrets
    }

    pub fn backups(&self, tool: ToolKind) -> Result<Vec<PathBuf>> {
        list_backups(&self.data_dir.join("backups").join(tool.as_str()))
    }

    pub fn restore_backup(&self, tool: ToolKind, backup: &Path) -> Result<()> {
        let file_name =
            backup
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| CoreError::ConfigParse {
                    path: backup.display().to_string(),
                    msg: "bad backup name".into(),
                })?;
        let original = file_name
            .rsplit_once('.')
            .map(|(n, _)| n)
            .unwrap_or(file_name);
        let adapter = self.adapter(tool);
        let target = adapter
            .config_paths()
            .into_iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(original))
            .ok_or_else(|| CoreError::ConfigParse {
                path: backup.display().to_string(),
                msg: format!("no config file named {original}"),
            })?;
        restore(backup, &target)
    }

    /// Deduplicate providers by `(id, base_url, protocol)` so a shared provider id
    /// with multiple endpoint/protocol configurations probes each unique target once.
    fn unique_probe_targets(providers: &[Provider]) -> Vec<&Provider> {
        let mut seen: std::collections::HashSet<(&str, Option<&str>, ProviderProtocol)> =
            std::collections::HashSet::new();
        let mut out = Vec::new();
        for p in providers {
            if seen.insert((p.id.as_str(), p.base_url.as_deref(), p.protocol)) {
                out.push(p);
            }
        }
        out
    }

    /// Aggregate per-(id, url, protocol) probe outcomes into one [`ProviderCatalogStatus`]
    /// per provider id, sorted by id.
    fn aggregate_catalog_status(
        per_provider: std::collections::BTreeMap<
            String,
            (usize, Vec<std::result::Result<(), String>>),
        >,
    ) -> CatalogRefreshReport {
        let mut total_models = 0usize;
        let mut providers = Vec::with_capacity(per_provider.len());
        for (provider_id, (models_count, results)) in per_provider {
            let any_ok = results.iter().any(std::result::Result::is_ok);
            if any_ok {
                total_models += models_count;
                providers.push(ProviderCatalogStatus {
                    provider_id,
                    models_count,
                    error: None,
                });
            } else {
                let errs: Vec<String> = results
                    .into_iter()
                    .filter_map(std::result::Result::err)
                    .collect();
                providers.push(ProviderCatalogStatus {
                    provider_id,
                    models_count: 0,
                    error: Some(if errs.is_empty() {
                        "no probe targets".to_string()
                    } else {
                        errs.join("; ")
                    }),
                });
            }
        }
        CatalogRefreshReport {
            total_models,
            providers,
        }
    }

    /// Resolve the upstream endpoint, protocol, and optional credential needed to
    /// probe a provider's `/v1/models` catalog out-of-band (e.g. from the TUI).
    pub fn resolve_probe_params(
        &self,
        provider: &Provider,
    ) -> std::result::Result<(String, ProviderProtocol, Option<String>), ProbeParamError> {
        let base_url = provider
            .base_url
            .clone()
            .ok_or(ProbeParamError::OfficialProvider)?;
        if let Ok(false) = self.is_domain_allowed(&base_url) {
            return Err(ProbeParamError::EgressBlocked);
        }
        // Only fall back to the global key when the provider's own key is
        // genuinely absent. A keyring backend error (e.g. user denied/canceled
        // the macOS Keychain prompt) must surface directly instead of popping up
        // a second prompt for the global key.
        let auth_key = match self.secrets().get(&provider.key_ref) {
            Ok(key) => Some(key),
            Err(CoreError::SecretNotFound(_)) => match self.secrets().get(GLOBAL_API_KEY_REF) {
                Ok(key) => Some(key),
                Err(CoreError::SecretNotFound(_)) => None,
                Err(e) => return Err(ProbeParamError::Keyring(e.to_string())),
            },
            Err(e) => return Err(ProbeParamError::Keyring(e.to_string())),
        };
        Ok((base_url, provider.protocol, auth_key))
    }
}

/// Error returned by [`Core::resolve_probe_params`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeParamError {
    #[error("official provider has no base_url")]
    OfficialProvider,
    #[error("blocked by egress policy")]
    EgressBlocked,
    #[error("keyring: {0}")]
    Keyring(String),
}

/// Probe a provider's `/v1/models` endpoint and return the discovered model IDs.
pub async fn probe_models_http(
    base_url: &str,
    protocol: ProviderProtocol,
    auth_key: Option<&str>,
    timeout: std::time::Duration,
) -> std::result::Result<Vec<String>, String> {
    let base = crate::adapters::with_v1_if_bare_host(base_url);
    let url = format!("{base}/models");

    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http client: {e}"))?;

    let mut req = client.get(&url);
    if let Some(key) = auth_key {
        req = req.header("Authorization", format!("Bearer {key}"));
        if protocol == ProviderProtocol::Messages {
            req = req
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        }
    }

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    parse_models_response(&bytes)
}

/// TCP connect timing for probing a provider endpoint. Returns elapsed
/// milliseconds, or `None` when the endpoint is unreachable within `timeout`.
pub fn probe_latency(host: &str, port: u16, timeout: std::time::Duration) -> Option<u128> {
    use std::net::{TcpStream, ToSocketAddrs};
    let addr = (host, port).to_socket_addrs().ok()?.next()?;
    let start = std::time::Instant::now();
    TcpStream::connect_timeout(&addr, timeout).ok()?;
    Some(start.elapsed().as_millis())
}

/// Parse `host:port` out of a base URL for the TCP latency probe.
/// Returns `None` when unparseable or the scheme has no known default port.
pub fn probe_target(base_url: &str) -> Option<(String, u16)> {
    let url = reqwest::Url::parse(base_url).ok()?;
    // url::Url's host_str() brackets IPv6 literals; normalize to the bare form.
    let host = url
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url.port_or_known_default()?;
    Some((host, port))
}

/// Parse model IDs from a `/v1/models` JSON payload (`{data:[{id}]}`,
/// `{models:[...]}`, or a top-level array), preserving order and deduplicating.
pub fn parse_models_response(bytes: &[u8]) -> std::result::Result<Vec<String>, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;

    let items = value
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| value.get("models").and_then(|v| v.as_array()))
        .or_else(|| value.as_array())
        .ok_or_else(|| "missing models array in response".to_string())?;

    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for item in items {
        let id = item
            .as_str()
            .or_else(|| item.get("id").and_then(|v| v.as_str()))
            .or_else(|| item.get("name").and_then(|v| v.as_str()));
        if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(id.to_string()) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

/// Extract every `_original_*` key from a provider's `extra` (or a
/// `capture_original_state` payload). Returns None when there are none.
/// Timeline label for a switch: the provider's model when known, else its id.
fn switch_label(p: &Provider) -> String {
    p.extra
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or(&p.id)
        .to_string()
}

fn original_state_keys(
    extra: &serde_json::Value,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let obj = extra.as_object()?;
    let out: serde_json::Map<String, serde_json::Value> = obj
        .iter()
        .filter(|(k, _)| k.starts_with("_original_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Merge `src` entries into `dst` for keys `dst` doesn't already have.
/// Returns whether anything was added.
fn merge_missing(
    dst: &mut serde_json::Map<String, serde_json::Value>,
    src: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    let mut changed = false;
    for (k, v) in src {
        if !dst.contains_key(k) {
            dst.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Provider, ToolKind};
    use crate::store::secrets::MockStore;
    use serde_json::json;

    fn setup() -> (tempfile::TempDir, Core) {
        std::env::set_var("XFADE_TEST_SKIP_SPAWN", "1");
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let core = Core::with_paths(&home, &data, Arc::new(MockStore::default())).unwrap();
        (dir, core)
    }

    fn input(id: &str) -> AddProviderInput {
        AddProviderInput {
            id: id.into(),
            tool: ToolKind::ClaudeCode,
            base_url: None,
            api_key: None,
            protocol: None,
            extra: serde_json::Value::Null,
            official: false,
            overwrite: false,
        }
    }

    #[test]
    fn add_from_input_applies_global_defaults_and_trims() {
        let (_dir, core) = setup();
        core.update_config(None, Some(" https://g.example "), Some("g-model"), None)
            .unwrap();
        core.set_global_api_key("sk-global").unwrap();

        let p = core.add_provider_from_input(input("  a  ")).unwrap();
        assert_eq!(p.id, "a");
        assert_eq!(p.base_url.as_deref(), Some("https://g.example"));
        assert_eq!(p.extra["model"], "g-model");
        assert_eq!(core.secrets().get(&p.key_ref).unwrap(), "sk-global");

        // Explicit values win and are trimmed; whitespace-only key falls back.
        let mut i = input("b");
        i.base_url = Some("  https://own.example ".into());
        i.api_key = Some("   ".into());
        i.extra = json!({"model": "own-model"});
        let p = core.add_provider_from_input(i).unwrap();
        assert_eq!(p.base_url.as_deref(), Some("https://own.example"));
        assert_eq!(p.extra["model"], "own-model");
        assert_eq!(core.secrets().get(&p.key_ref).unwrap(), "sk-global");
    }

    #[test]
    fn add_from_input_official_skips_global_url_model_and_key() {
        let (_dir, core) = setup();
        core.update_config(
            None,
            Some("https://g.example"),
            Some("g-model"),
            Some("openai-completions"),
        )
        .unwrap();
        core.set_global_api_key("sk-global").unwrap();

        let mut i = input("off");
        i.official = true;
        let p = core.add_provider_from_input(i).unwrap();
        assert!(p.is_official());
        assert!(p.extra.is_null(), "official must not inherit model/api");
        assert!(core.secrets().get(&p.key_ref).is_err(), "no key stored");
    }

    #[test]
    fn add_from_input_requires_key_for_third_party() {
        let (_dir, core) = setup();
        let mut i = input("x");
        i.base_url = Some("https://x.example".into());
        let err = core.add_provider_from_input(i).unwrap_err();
        assert!(matches!(err, CoreError::MissingApiKey(_)), "{err}");
        assert!(core.list(Some(ToolKind::ClaudeCode)).unwrap().is_empty());
    }

    #[test]
    fn add_from_input_rejects_blank_id() {
        let (_dir, core) = setup();
        assert!(core.add_provider_from_input(input("   ")).is_err());
    }

    #[test]
    fn add_from_input_duplicate_errors_unless_overwrite() {
        let (_dir, core) = setup();
        let mut first = input("dup");
        first.base_url = Some("https://one.example".into());
        first.api_key = Some("sk-one".into());
        core.add_provider_from_input(first).unwrap();

        let mut again = input("dup");
        again.base_url = Some("https://two.example".into());
        again.api_key = Some("sk-two".into());
        let err = core.add_provider_from_input(again.clone()).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        let kept = core.list(Some(ToolKind::ClaudeCode)).unwrap();
        assert_eq!(kept[0].base_url.as_deref(), Some("https://one.example"));
        assert_eq!(core.secrets().get(&kept[0].key_ref).unwrap(), "sk-one");

        again.overwrite = true;
        core.add_provider_from_input(again).unwrap();
        let replaced = core.list(Some(ToolKind::ClaudeCode)).unwrap();
        assert_eq!(replaced[0].base_url.as_deref(), Some("https://two.example"));
    }

    #[test]
    fn effective_base_url_prefers_requested_then_global() {
        let (_dir, core) = setup();
        assert_eq!(core.effective_base_url(None, false), None);
        core.update_config(None, Some("https://g.example"), None, None)
            .unwrap();
        assert_eq!(
            core.effective_base_url(Some("  "), false).as_deref(),
            Some("https://g.example")
        );
        assert_eq!(
            core.effective_base_url(Some(" https://r.example "), false)
                .as_deref(),
            Some("https://r.example")
        );
        assert_eq!(
            core.effective_base_url(Some("https://r.example"), true),
            None
        );
    }

    #[test]
    fn injected_store_has_no_resolved_backend() {
        let (_dir, core) = setup();
        assert_eq!(core.active_secrets_backend(), None);
    }

    #[test]
    fn add_and_use_claude_provider_direct() {
        let (dir, core) = setup();
        let p = Provider::new(
            "kimi",
            ToolKind::ClaudeCode,
            Some("https://api.moonshot.cn/anthropic".into()),
        );
        core.add_provider(p, Some("sk-test")).unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", true)
            .unwrap();

        let s = std::fs::read_to_string(dir.path().join("home/.claude/settings.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(doc["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-test");

        let cur = core.current(ToolKind::ClaudeCode).unwrap().unwrap();
        assert_eq!(cur.id, "kimi");
    }

    #[test]
    fn add_and_use_claude_provider_gateway_default() {
        let (dir, core) = setup();
        let p = Provider::new(
            "kimi",
            ToolKind::ClaudeCode,
            Some("https://api.moonshot.cn/anthropic".into()),
        );
        core.add_provider(p, Some("sk-test")).unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", false)
            .unwrap();

        let s = std::fs::read_to_string(dir.path().join("home/.claude/settings.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(doc["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:24860");
        assert!(doc["env"]["ANTHROPIC_AUTH_TOKEN"]
            .as_str()
            .unwrap()
            .starts_with("xfade-local-claude-"));
        assert!(!s.contains("sk-test"));

        let routes = core.db().get_tool_routes("claude").unwrap().unwrap();
        assert_eq!(routes.0, vec!["kimi".to_string()]);
    }

    #[test]
    fn first_use_auto_imports_current_config() {
        let (dir, core) = setup();
        std::fs::create_dir_all(dir.path().join("home/.claude")).unwrap();
        std::fs::write(
            dir.path().join("home/.claude/settings.json"),
            json!({"env": {"ANTHROPIC_BASE_URL": "https://relay", "ANTHROPIC_AUTH_TOKEN": "sk-old"}}).to_string(),
        ).unwrap();

        let p = Provider::new("kimi", ToolKind::ClaudeCode, Some("https://x".into()));
        core.add_provider(p, Some("sk-new")).unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", true)
            .unwrap();

        let imported = core
            .list(Some(ToolKind::ClaudeCode))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "imported")
            .unwrap();
        assert_eq!(imported.base_url.as_deref(), Some("https://relay"));

        core.use_provider(ToolKind::ClaudeCode, "imported", true)
            .unwrap();
        let s = std::fs::read_to_string(dir.path().join("home/.claude/settings.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(doc["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-old");
    }

    #[test]
    fn use_official_clears_claude_env() {
        let (dir, core) = setup();
        core.add_provider(
            Provider::new("kimi", ToolKind::ClaudeCode, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        core.add_provider(Provider::new("official", ToolKind::ClaudeCode, None), None)
            .unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", true)
            .unwrap();
        core.use_provider(ToolKind::ClaudeCode, "official", false)
            .unwrap();

        let s = std::fs::read_to_string(dir.path().join("home/.claude/settings.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert!(doc["env"].get("ANTHROPIC_BASE_URL").is_none());
    }

    #[test]
    fn remove_active_rejected() {
        let (_dir, core) = setup();
        core.add_provider(
            Provider::new("kimi", ToolKind::Codex, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        core.use_provider(ToolKind::Codex, "kimi", true).unwrap();
        let err = core.remove(ToolKind::Codex, "kimi").unwrap_err();
        assert!(matches!(err, CoreError::ActiveProviderRemoval(_)));
    }

    #[test]
    fn use_creates_backup() {
        let (dir, core) = setup();
        std::fs::create_dir_all(dir.path().join("home/.claude")).unwrap();
        std::fs::write(dir.path().join("home/.claude/settings.json"), "{}").unwrap();
        core.add_provider(
            Provider::new("kimi", ToolKind::ClaudeCode, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", true)
            .unwrap();
        let backups = std::fs::read_dir(dir.path().join("data/backups/claude")).unwrap();
        assert_eq!(backups.count(), 1);
    }

    #[test]
    fn use_unknown_provider_errors() {
        let (_dir, core) = setup();
        assert!(core.use_provider(ToolKind::Codex, "nope", false).is_err());
    }

    #[test]
    fn use_opencode_official_removes_previous_custom() {
        let (dir, core) = setup();
        core.add_provider(
            Provider::new("kimi", ToolKind::OpenCode, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        core.add_provider(Provider::new("official", ToolKind::OpenCode, None), None)
            .unwrap();
        core.use_provider(ToolKind::OpenCode, "kimi", true).unwrap();
        core.use_provider(ToolKind::OpenCode, "official", false)
            .unwrap();

        let doc: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("home/.config/opencode/opencode.json"))
                .unwrap(),
        )
        .unwrap();
        assert!(doc["provider"].get("kimi").is_none());
    }

    #[test]
    fn core_clone_shares_db() {
        let (_dir, core) = setup();
        core.add_provider(
            Provider::new("kimi", ToolKind::Codex, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        let core2 = core.clone();
        core2
            .add_provider(
                Provider::new("bak", ToolKind::Codex, Some("https://y".into())),
                Some("k2"),
            )
            .unwrap();
        assert_eq!(core.list(Some(ToolKind::Codex)).unwrap().len(), 2);
    }

    // ----- P0-1: OMP/Pi restore the original defaultProvider on switch to official -----

    fn read_settings_pi(dir: &tempfile::TempDir) -> serde_json::Value {
        let s = std::fs::read_to_string(dir.path().join("home/.pi/agent/settings.json")).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn write_initial_pi(dir: &tempfile::TempDir) {
        std::fs::create_dir_all(dir.path().join("home/.pi/agent")).unwrap();
        std::fs::write(
            dir.path().join("home/.pi/agent/settings.json"),
            json!({"defaultProvider": "anthropic", "defaultModel": "claude-sonnet-4"}).to_string(),
        )
        .unwrap();
    }

    #[test]
    fn pi_switch_to_custom_then_official_restores_default_provider() {
        let (dir, core) = setup();
        write_initial_pi(&dir);

        // Add + switch to third-party
        let mut p = Provider::new("kimi", ToolKind::Pi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o"});
        core.add_provider(p, Some("sk-test")).unwrap();
        core.use_provider(ToolKind::Pi, "kimi", true).unwrap();

        // After switching to third-party: defaultProvider should be set to xfade
        assert_eq!(read_settings_pi(&dir)["defaultProvider"], "xfade");
        // And the third-party provider's extra should persist _original_default_provider
        let stored = core
            .list(Some(ToolKind::Pi))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "kimi")
            .unwrap();
        assert_eq!(stored.extra["_original_default_provider"], "anthropic");

        // Add + switch to official
        core.add_provider(Provider::new("official", ToolKind::Pi, None), None)
            .unwrap();
        core.use_provider(ToolKind::Pi, "official", false).unwrap();

        // After switching to official: defaultProvider should restore to anthropic
        assert_eq!(
            read_settings_pi(&dir)["defaultProvider"],
            "anthropic",
            "switching to official must restore the original defaultProvider"
        );
    }

    #[test]
    fn pi_switch_between_two_customs_preserves_original_default() {
        // Rapid A→B switch: B should inherit A's saved _original_default_provider
        // rather than reading "xfade".
        let (dir, core) = setup();
        write_initial_pi(&dir);

        let mut a = Provider::new("a", ToolKind::Pi, Some("http://a".into()));
        a.extra = json!({"model": "gpt-4o"});
        core.add_provider(a, Some("k1")).unwrap();

        let mut b = Provider::new("b", ToolKind::Pi, Some("http://b".into()));
        b.extra = json!({"model": "gpt-4o"});
        core.add_provider(b, Some("k2")).unwrap();

        core.use_provider(ToolKind::Pi, "a", true).unwrap();
        core.use_provider(ToolKind::Pi, "b", true).unwrap();

        let stored_b = core
            .list(Some(ToolKind::Pi))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "b")
            .unwrap();
        assert_eq!(
            stored_b.extra["_original_default_provider"], "anthropic",
            "B should inherit A's saved original value, not treat \"xfade\" as the original"
        );

        // Switch to official to restore
        core.add_provider(Provider::new("official", ToolKind::Pi, None), None)
            .unwrap();
        core.use_provider(ToolKind::Pi, "official", false).unwrap();
        assert_eq!(read_settings_pi(&dir)["defaultProvider"], "anthropic");
    }

    #[test]
    fn omp_switch_to_custom_then_official_restores_default_provider() {
        let (dir, core) = setup();
        std::fs::create_dir_all(dir.path().join("home/.omp/agent")).unwrap();
        std::fs::write(
            dir.path().join("home/.omp/agent/settings.json"),
            json!({"defaultProvider": "anthropic", "defaultModel": "claude-sonnet-4"}).to_string(),
        )
        .unwrap();

        let mut p = Provider::new("kimi", ToolKind::OhMyPi, Some("http://x".into()));
        p.extra = json!({"model": "gpt-4o"});
        core.add_provider(p, Some("sk-test")).unwrap();
        core.use_provider(ToolKind::OhMyPi, "kimi", true).unwrap();

        let s = std::fs::read_to_string(dir.path().join("home/.omp/agent/settings.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["defaultProvider"], "xfade");

        core.add_provider(Provider::new("official", ToolKind::OhMyPi, None), None)
            .unwrap();
        core.use_provider(ToolKind::OhMyPi, "official", false)
            .unwrap();

        let s = std::fs::read_to_string(dir.path().join("home/.omp/agent/settings.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["defaultProvider"], "anthropic");
    }

    #[test]
    fn claude_codex_opencode_unaffected_by_original_capture() {
        // Regression: capture_original_state defaults to None for claude/codex/opencode,
        // so patch_original_capture must not write _original_default_provider into extra.
        let (dir, core) = setup();
        core.add_provider(
            Provider::new("kimi", ToolKind::ClaudeCode, Some("https://x".into())),
            Some("k"),
        )
        .unwrap();
        core.use_provider(ToolKind::ClaudeCode, "kimi", true)
            .unwrap();
        let stored = core
            .list(Some(ToolKind::ClaudeCode))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "kimi")
            .unwrap();
        assert!(
            stored.extra.get("_original_default_provider").is_none(),
            "claude_code must not get _original_default_provider written"
        );
        let _ = dir;
    }

    #[test]
    fn codex_original_model_restored_through_service_layer() {
        // Regression: patch_original_capture used to only recognize
        // _original_default_provider, so Codex's _original_model capture was
        // silently dropped and switching back to official deleted the user's
        // top-level `model` instead of restoring it.
        let (dir, core) = setup();
        let codex_dir = dir.path().join("home/.codex");
        std::fs::create_dir_all(&codex_dir).unwrap();
        std::fs::write(codex_dir.join("config.toml"), "model = \"gpt-5-codex\"\n").unwrap();

        let mut p = Provider::new("glm", ToolKind::Codex, Some("https://x/v1".into()));
        p.extra = json!({"model": "glm-5-2-260617"});
        core.add_provider(p, Some("k")).unwrap();
        core.use_provider(ToolKind::Codex, "glm", true).unwrap();

        // The capture must have been persisted on the third-party provider.
        let stored = core
            .list(Some(ToolKind::Codex))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "glm")
            .unwrap();
        assert_eq!(stored.extra["_original_model"], "gpt-5-codex");

        core.add_provider(Provider::new("official", ToolKind::Codex, None), None)
            .unwrap();
        core.use_provider(ToolKind::Codex, "official", false)
            .unwrap();

        let cfg = std::fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(
            cfg.contains("model = \"gpt-5-codex\""),
            "original model must be restored, got: {cfg}"
        );
    }

    #[test]
    fn cline_original_last_used_restored_through_service_layer() {
        let (dir, core) = setup();
        let settings_dir = dir.path().join("home/.cline/data/settings");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("providers.json"),
            json!({"version":1, "lastUsedProvider":"openrouter", "modes":{}, "providers":{}})
                .to_string(),
        )
        .unwrap();

        let mut p = Provider::new(
            "glm",
            ToolKind::Cline,
            Some("http://127.0.0.1:24860".into()),
        );
        p.extra = json!({"model": "glm-5-2-260617"});
        core.add_provider(p, Some("k")).unwrap();
        core.use_provider(ToolKind::Cline, "glm", true).unwrap();

        core.add_provider(Provider::new("official", ToolKind::Cline, None), None)
            .unwrap();
        core.use_provider(ToolKind::Cline, "official", false)
            .unwrap();

        let doc: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(settings_dir.join("providers.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(doc["lastUsedProvider"], "openrouter");
    }

    // ----- keyring migration: agent-switch/ prefix → xfade/ -----

    /// Seed legacy data: a provider in the DB with an `agent-switch/`-prefixed
    /// key_ref, and the corresponding key holding a secret in the store.
    fn seed_legacy(core: &Core, secrets: &MockStore) {
        let mut p = Provider::new("kimi", ToolKind::Codex, Some("https://x".into()));
        p.key_ref = "agent-switch/codex/kimi".into();
        core.db.upsert(&p).unwrap();
        secrets.set("agent-switch/codex/kimi", "sk-legacy").unwrap();

        // A provider without a secret (official): should also get its key_ref unified
        let mut official = Provider::new("official", ToolKind::Codex, None);
        official.key_ref = "agent-switch/codex/official".into();
        core.db.upsert(&official).unwrap();
    }

    #[test]
    fn keyring_migration_moves_secret_and_updates_db() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let secrets = Arc::new(MockStore::default());

        // Seed legacy data using a bare DB + store first
        {
            let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();
            seed_legacy(&core, &secrets);
        }

        // Re-initialize Core → triggers migration
        let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();

        // db key_ref has been updated to the new prefix
        let stored = core
            .list(Some(ToolKind::Codex))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "kimi")
            .unwrap();
        assert_eq!(stored.key_ref, "xfade/codex/kimi");

        // secret moved to the new key, old key removed
        assert_eq!(core.secrets().get("xfade/codex/kimi").unwrap(), "sk-legacy");
        assert!(core.secrets().get("agent-switch/codex/kimi").is_err());

        // the provider without a secret also got its key_ref format unified
        let official = core
            .list(Some(ToolKind::Codex))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "official")
            .unwrap();
        assert_eq!(official.key_ref, "xfade/codex/official");
    }

    #[test]
    fn keyring_migration_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let secrets = Arc::new(MockStore::default());

        {
            let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();
            seed_legacy(&core, &secrets);
        }

        // Initialize twice in a row (migration is idempotent: no error, no data loss)
        Core::with_paths(&home, &data, secrets.clone()).unwrap();
        let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();

        assert_eq!(
            core.secrets().get("xfade/codex/kimi").unwrap(),
            "sk-legacy",
            "repeated migration must not lose the secret"
        );
    }

    #[test]
    fn new_providers_use_xfade_prefix() {
        let p = Provider::new("kimi", ToolKind::Codex, Some("https://x".into()));
        assert_eq!(p.key_ref, "xfade/codex/kimi");
        assert!(p.key_ref.starts_with("xfade/"));
    }

    #[test]
    fn keyring_migration_syncs_db_when_secret_already_at_new_key() {
        // Regression: a prior half-finished migration left the secret at the NEW key
        // but the DB key_ref still on the legacy prefix. Migration must sync the DB
        // directly (and must NOT try to read the legacy key, which on KeyringStore
        // would hit the legacy service and can trigger a cancelled keychain prompt).
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let secrets = Arc::new(MockStore::default());

        {
            let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();
            let mut p = Provider::new("kimi", ToolKind::Codex, Some("https://x".into()));
            p.key_ref = "agent-switch/codex/kimi".into();
            core.db.upsert(&p).unwrap();
            // secret already migrated to the new key; legacy key holds nothing
            secrets.set("xfade/codex/kimi", "sk-new").unwrap();
        }

        let core = Core::with_paths(&home, &data, secrets.clone()).unwrap();
        let stored = core
            .list(Some(ToolKind::Codex))
            .unwrap()
            .into_iter()
            .find(|p| p.id == "kimi")
            .unwrap();
        assert_eq!(stored.key_ref, "xfade/codex/kimi");
        assert_eq!(core.secrets().get("xfade/codex/kimi").unwrap(), "sk-new");
    }

    #[test]
    fn parse_models_response_supports_data_models_and_array_shapes() {
        let openai =
            br#"{"object":"list","data":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"},{"id":"gpt-4o"}]}"#;
        assert_eq!(
            parse_models_response(openai).unwrap(),
            vec!["gpt-4o".to_string(), "gpt-4o-mini".to_string()]
        );

        let wrapped = br#"{"models":[{"name":"claude-sonnet-5.5"},"claude-haiku-5.5"]}"#;
        assert_eq!(
            parse_models_response(wrapped).unwrap(),
            vec![
                "claude-sonnet-5.5".to_string(),
                "claude-haiku-5.5".to_string()
            ]
        );

        let arr = br#"[{"id":"deepseek-chat"}]"#;
        assert_eq!(
            parse_models_response(arr).unwrap(),
            vec!["deepseek-chat".to_string()]
        );

        assert!(parse_models_response(br#"{"ok":true}"#).is_err());
    }

    #[test]
    fn resolve_probe_params_rejects_official_and_returns_key_for_custom() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();

        let official = Provider::new("anthropic", ToolKind::ClaudeCode, None);
        assert!(core.resolve_probe_params(&official).is_err());

        let custom = Provider::new(
            "ds",
            ToolKind::ClaudeCode,
            Some("https://api.deepseek.com".into()),
        );
        core.add_provider(custom.clone(), Some("sk-ds")).unwrap();
        let (url, proto, key) = core.resolve_probe_params(&custom).unwrap();
        assert_eq!(url, "https://api.deepseek.com");
        assert_eq!(proto, ProviderProtocol::Chat);
        assert_eq!(key.as_deref(), Some("sk-ds"));
    }

    #[test]
    fn resolve_probe_params_does_not_fallback_on_keyring_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingErrorStore(AtomicUsize);
        impl SecretStore for CountingErrorStore {
            fn set(&self, _: &str, _: &str) -> Result<()> {
                Ok(())
            }
            fn get(&self, _: &str) -> Result<String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(CoreError::Keyring("User canceled".into()))
            }
            fn delete(&self, _: &str) -> Result<()> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(CountingErrorStore(AtomicUsize::new(0)));
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            store.clone(),
        )
        .unwrap();
        let custom = Provider::new(
            "ds",
            ToolKind::ClaudeCode,
            Some("https://api.deepseek.com".into()),
        );
        core.add_provider(custom.clone(), None).unwrap();
        let err = core.resolve_probe_params(&custom).unwrap_err();
        assert!(matches!(err, ProbeParamError::Keyring(_)));
        assert_eq!(
            store.0.load(Ordering::SeqCst),
            1,
            "must not fall back to global_api_key after a keyring error"
        );
    }

    #[test]
    fn probe_target_parses_http_https_and_explicit_port() {
        assert_eq!(
            probe_target("https://api.example.com/v1"),
            Some(("api.example.com".to_string(), 443))
        );
        assert_eq!(
            probe_target("http://127.0.0.1:8080"),
            Some(("127.0.0.1".to_string(), 8080))
        );
    }

    #[test]
    fn unique_probe_targets_dedups_by_id_url_and_protocol() {
        let mut p1 = Provider::new("devops", ToolKind::ClaudeCode, Some("https://gw/a".into()));
        p1.protocol = ProviderProtocol::Messages;
        let mut p2 = Provider::new("devops", ToolKind::Codex, Some("https://gw/a".into()));
        p2.protocol = ProviderProtocol::Messages; // exact duplicate (id, url, protocol)
        let mut p3 = Provider::new("devops", ToolKind::Codex, Some("https://gw/v1".into()));
        p3.protocol = ProviderProtocol::Responses; // different url + protocol
        let p4 = Provider::new("office", ToolKind::OpenCode, Some("https://gw/a".into()));

        let list = vec![p1, p2, p3, p4];
        let targets = Core::unique_probe_targets(&list);
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0].id, "devops");
        assert_eq!(targets[1].id, "devops");
        assert_eq!(targets[1].protocol, ProviderProtocol::Responses);
        assert_eq!(targets[2].id, "office");
    }

    #[test]
    fn aggregate_catalog_status_merges_per_provider_outcomes() {
        let mut per_provider = std::collections::BTreeMap::new();
        per_provider.insert(
            "devops".to_string(),
            (5usize, vec![Err("401".to_string()), Ok(())]),
        );
        per_provider.insert(
            "office".to_string(),
            (
                0usize,
                vec![Err("timeout".to_string()), Err("502".to_string())],
            ),
        );

        let report = Core::aggregate_catalog_status(per_provider);
        assert_eq!(report.total_models, 5);
        assert_eq!(report.providers.len(), 2);
        assert_eq!(report.providers[0].provider_id, "devops");
        assert_eq!(report.providers[0].models_count, 5);
        assert_eq!(report.providers[0].error, None);
        assert_eq!(report.providers[1].provider_id, "office");
        assert_eq!(report.providers[1].models_count, 0);
        assert_eq!(report.providers[1].error.as_deref(), Some("timeout; 502"));
    }
}
