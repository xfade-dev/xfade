use crate::adapters::{
    adapter_for, has_positive_u64, model_ids, native_model_entry, positive_extra_u32, ToolAdapter,
};
use crate::backup::{backup_file, list_backups, restore};
use crate::error::{CoreError, Result};
use crate::models::{Provider, ProviderProtocol, ToolKind};
use crate::store::config::{Config, SecretsBackend, GLOBAL_API_KEY_REF};
use crate::store::db::Database;
use crate::store::secrets::{FileStore, KeyringStore, SecretStore, VaultStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod catalog;
mod routing;
#[cfg(test)]
mod tests;

pub use catalog::*;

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

/// Summary of how existing tool-specific matrix rows (`tier_routes` / `model_overrides`)
/// interact with the active provider after switching via `use_provider`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatrixSwitchNotice {
    /// Tiers where `active_id` has no matrix cell while another provider still inside
    /// `tool_routes` does (so `active_id` will be excluded as `NotInMatrix`).
    pub shadowed_tiers: Vec<(crate::model_alias::Tier, Vec<String>)>,
    /// Model override keys where `active_id` has no matrix cell while another provider
    /// still inside `tool_routes` does.
    pub shadowed_overrides: Vec<(String, Vec<String>)>,
    /// Provider IDs in tool-specific matrix rows ignored because they are outside
    /// `tool_routes`.
    pub ignored_outside_providers: Vec<String>,
}

impl MatrixSwitchNotice {
    pub fn is_empty(&self) -> bool {
        self.shadowed_tiers.is_empty()
            && self.shadowed_overrides.is_empty()
            && self.ignored_outside_providers.is_empty()
    }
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
    /// - `XFADE_HOME` / `HOME` / platform home (`USERPROFILE` on Windows): tool config root.
    /// - `XFADE_DATA_DIR`: self data dir, defaults to `<config_dir>/xfade` (`~/.config/xfade`).
    /// - Secret backend resolution (highest to lowest priority):
    ///   1. `XFADE_SECRETS` env (`file` | `keyring`),
    ///   2. `<data_dir>/config.json` `secrets` field (see `xfade config`),
    ///   3. default: system keyring (single master key + encrypted `vault.enc`).
    pub fn from_env() -> Result<Self> {
        let paths = crate::paths::AppPaths::try_from_env()?;
        let home = &paths.home_dir;
        let data = paths.data_dir;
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
        let mut cfg = Config::try_load(&self.data_dir)?;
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

    /// Choose the default tool to focus on startup: the first tool in
    /// `ToolKind::ALL` order that has at least one configured provider, or
    /// `ToolKind::ClaudeCode` when no tool has any providers yet.
    pub fn default_tool(&self) -> Result<ToolKind> {
        let providers = self.db.list(None)?;
        Ok(ToolKind::ALL
            .iter()
            .copied()
            .find(|t| providers.iter().any(|p| p.tool == *t))
            .unwrap_or(ToolKind::ClaudeCode))
    }

    /// Resolve which agent tools are shown on the home screen.
    ///
    /// In automatic mode (`visible_tools` absent in `config.json`), returns
    /// Claude Code, Codex, and every tool that has at least one provider
    /// configured in the database, in canonical `ToolKind::ALL` order.
    /// When the user has explicitly saved `visible_tools`, returns that list.
    pub fn visible_tools(&self) -> Result<Vec<ToolKind>> {
        if let Some(explicit) = self.config().visible_tool_kinds() {
            return Ok(explicit);
        }
        let providers = self.db.list(None)?;
        Ok(ToolKind::ALL
            .iter()
            .copied()
            .filter(|t| {
                matches!(t, ToolKind::ClaudeCode | ToolKind::Codex)
                    || providers.iter().any(|p| p.tool == *t)
            })
            .collect())
    }

    /// Set which agent tools are shown on the home screen and persist it.
    /// Purely a display preference: every tool keeps working through the CLI
    /// and the proxy whether or not it is listed.
    pub fn update_visible_tools(&self, tools: &[ToolKind]) -> Result<()> {
        let mut cfg = Config::try_load(&self.data_dir)?;
        cfg.set_visible_tool_kinds(tools);
        cfg.save(&self.data_dir)
    }

    /// Restore automatic home-screen tool visibility by clearing
    /// `visible_tools` from `config.json`.
    pub fn reset_visible_tools(&self) -> Result<()> {
        let mut cfg = Config::try_load(&self.data_dir)?;
        cfg.clear_visible_tools();
        cfg.save(&self.data_dir)
    }

    /// Enable or disable the macOS "allow all applications" ACL for newly written
    /// Keychain entries.
    pub fn set_keychain_allow_all(&self, allow_all: bool) -> Result<Config> {
        let mut cfg = Config::try_load(&self.data_dir)?;
        cfg.keychain_allow_all = allow_all;
        cfg.save(&self.data_dir)?;
        self.secrets.set_allow_all_acl(allow_all);
        Ok(cfg)
    }

    /// Require (or stop requiring) a valid client token on proxy requests.
    /// Takes effect the next time the proxy/daemon starts.
    pub fn set_require_client_token(&self, required: bool) -> Result<Config> {
        let mut cfg = Config::try_load(&self.data_dir)?;
        cfg.require_client_token = required;
        cfg.save(&self.data_dir)?;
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
        let mut cfg = Config::try_load(&self.data_dir)?;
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
        let mut cfg = Config::try_load(&self.data_dir)?;
        cfg.idle_timeout_secs = secs;
        cfg.save(&self.data_dir)?;
        Ok(cfg)
    }

    /// Edit a provider (when `key` is `Some`, also rotate the keyring secret).
    /// Preserves any `_original_*` keys already captured in DB if omitted from `provider.extra`.
    pub fn update_provider(&self, provider: &Provider, api_key: Option<&str>) -> Result<()> {
        let existing = self.db.get(provider.tool, &provider.id)?.ok_or_else(|| {
            CoreError::ProviderNotFound(format!("{}/{}", provider.tool, provider.id))
        })?;
        let mut to_save = provider.clone();
        if let Some(orig) = original_state_keys(&existing.extra) {
            let mut extra = to_save.extra.as_object().cloned().unwrap_or_default();
            if merge_missing(&mut extra, &orig) {
                to_save.extra = serde_json::Value::Object(extra);
            }
        }
        if let Some(key) = api_key {
            self.secrets.set(&to_save.key_ref, key)?;
        }
        self.db.upsert(&to_save)
    }

    /// Edit a provider and, if it is currently active for its tool, re-apply
    /// the tool's on-disk config preserving direct vs gateway mode.
    /// Returns `true` when the active provider was re-applied.
    pub fn update_provider_and_reapply(
        &self,
        provider: &Provider,
        api_key: Option<&str>,
    ) -> Result<bool> {
        let existing = self.db.get(provider.tool, &provider.id)?.ok_or_else(|| {
            CoreError::ProviderNotFound(format!("{}/{}", provider.tool, provider.id))
        })?;
        let was_active = existing.is_active;
        self.update_provider(provider, api_key)?;
        if was_active {
            let direct = self.is_direct(provider.tool).unwrap_or(false);
            self.use_provider(provider.tool, &provider.id, direct)?;
            return Ok(true);
        }
        Ok(false)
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
        let p = self.enrich_model_metadata(p)?;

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

            if let Err(e) = crate::daemon_spawner::ensure_gateway_running(&self.data_dir, port) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }

            let tm = crate::store::tokens::TokenManager::new(Arc::new(self.db.clone()));
            let local_token = tm.get_or_create(tool)?;

            if let Err(e) = adapter.apply_gateway(&p, &local_token, port) {
                Self::rollback_backups(&backed_up);
                return Err(e);
            }

            match self.db.get_tool_routes(tool.as_str())? {
                Some((existing_routes, existing_override, existing_proto))
                    if existing_routes.len() > 1 =>
                {
                    let mut updated = Vec::with_capacity(existing_routes.len() + 1);
                    updated.push(id.to_string());
                    for r in existing_routes {
                        if r != id && self.db.get(tool, &r)?.is_some() {
                            updated.push(r);
                        }
                    }
                    self.db.set_tool_routes(
                        tool.as_str(),
                        &updated,
                        existing_override.as_deref(),
                        &existing_proto,
                    )?;
                }
                Some((_, existing_override, existing_proto))
                    if existing_override.is_some() || existing_proto != "chat" =>
                {
                    self.db.set_tool_routes(
                        tool.as_str(),
                        &[id.to_string()],
                        existing_override.as_deref(),
                        &existing_proto,
                    )?;
                }
                _ => {
                    self.db
                        .set_tool_routes(tool.as_str(), &[id.to_string()], None, "chat")?;
                }
            }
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

    pub fn enrich_model_metadata(&self, mut p: Provider) -> Result<Provider> {
        let tool = p.tool;
        if p.is_official()
            || !matches!(
                tool,
                ToolKind::Pi
                    | ToolKind::OhMyPi
                    | ToolKind::OpenClaw
                    | ToolKind::OpenCode
                    | ToolKind::Cline
                    | ToolKind::Codex
            )
        {
            return Ok(p);
        }
        let rows = self.db.list_provider_model_catalog(&p)?;
        let fallback_cw = positive_extra_u32(&p.extra, "context_window");
        let fallback_max = positive_extra_u32(&p.extra, "max_tokens");
        let is_pi = tool == ToolKind::Pi;
        // Pi must still precompute provider-level `compat` from the original
        // upstream URL/protocol even when there are no catalog rows or limits.
        if !is_pi && rows.is_empty() && fallback_cw.is_none() && fallback_max.is_none() {
            return Ok(p);
        }
        let ids = model_ids(&p.extra);
        let catalog: std::collections::HashMap<String, crate::store::db::ModelCatalogEntry> =
            rows.into_iter().map(|r| (r.id.clone(), r)).collect();
        let mut extra = p.extra.as_object().cloned().unwrap_or_default();
        let active_id = p
            .extra
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| ids.first().map(String::as_str));
        let effective_api = crate::adapters::resolve_pi_style_api(
            &p,
            p.base_url.as_deref().unwrap_or_default(),
            None,
        );
        let mut has_confirmed_reasoning = false;

        if !ids.is_empty()
            && (!catalog.is_empty() || fallback_cw.is_some() || fallback_max.is_some() || is_pi)
        {
            match tool {
                ToolKind::Pi | ToolKind::OhMyPi | ToolKind::OpenClaw | ToolKind::Cline => {
                    let native = p.extra.get("models").and_then(|v| v.as_array());
                    let entries: Vec<serde_json::Value> = ids
                        .iter()
                        .map(|id| {
                            let mut entry = native_model_entry(native, id)
                                .filter(|v| v.is_object())
                                .unwrap_or_else(|| serde_json::json!({ "id": id }));
                            let obj = entry.as_object_mut().expect("entry is object");
                            obj.entry("id".to_string())
                                .or_insert_with(|| serde_json::json!(id));
                            let (catalog_cw, catalog_max, catalog_cap) = catalog
                                .get(id)
                                .map(|r| {
                                    (
                                        r.context_window,
                                        r.max_output_tokens,
                                        r.capabilities.as_ref(),
                                    )
                                })
                                .unwrap_or((None, None, None));
                            if let Some(cw) = catalog_cw.or(fallback_cw) {
                                if !has_positive_u64(obj, "contextWindow") {
                                    obj.insert("contextWindow".to_string(), serde_json::json!(cw));
                                }
                            }
                            if let Some(max_tokens) = catalog_max.or(fallback_max) {
                                if !has_positive_u64(obj, "maxTokens") {
                                    obj.insert(
                                        "maxTokens".to_string(),
                                        serde_json::json!(max_tokens),
                                    );
                                }
                            }
                            if is_pi {
                                if let Some(cap) = catalog_cap {
                                    if !obj.contains_key("reasoning") {
                                        if let Some(supported) = cap.supported {
                                            obj.insert(
                                                "reasoning".to_string(),
                                                serde_json::json!(supported),
                                            );
                                        }
                                    }
                                    let effective_reasoning =
                                        obj.get("reasoning").and_then(|v| v.as_bool());
                                    if effective_reasoning != Some(false) {
                                        if let Some(level_map) = cap.pi_thinking_level_map() {
                                            let map_val = obj
                                                .entry("thinkingLevelMap".to_string())
                                                .or_insert_with(|| serde_json::json!({}));
                                            if let Some(map_obj) = map_val.as_object_mut() {
                                                merge_missing(map_obj, &level_map);
                                            }
                                        }
                                        if p.protocol == ProviderProtocol::Messages
                                            && effective_api == "anthropic-messages"
                                            && cap.is_adaptive_only()
                                        {
                                            let provider_has_override = p
                                                .extra
                                                .get("compat")
                                                .and_then(|v| v.as_object())
                                                .is_some_and(|m| {
                                                    m.contains_key("forceAdaptiveThinking")
                                                });
                                            let model_has_override = obj
                                                .get("compat")
                                                .and_then(|v| v.as_object())
                                                .is_some_and(|m| {
                                                    m.contains_key("forceAdaptiveThinking")
                                                });
                                            if !provider_has_override && !model_has_override {
                                                let compat_val = obj
                                                    .entry("compat".to_string())
                                                    .or_insert_with(|| serde_json::json!({}));
                                                if let Some(compat_obj) = compat_val.as_object_mut()
                                                {
                                                    compat_obj.insert(
                                                        "forceAdaptiveThinking".to_string(),
                                                        serde_json::json!(true),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                if obj.get("reasoning").and_then(|v| v.as_bool()) == Some(true) {
                                    has_confirmed_reasoning = true;
                                }
                            }
                            entry
                        })
                        .collect();
                    if !(is_pi
                        && catalog.is_empty()
                        && fallback_cw.is_none()
                        && fallback_max.is_none()
                        && p.extra.get("models").is_none())
                    {
                        extra.insert("models".to_string(), serde_json::Value::Array(entries));
                    }
                }
                ToolKind::OpenCode => {
                    let mut models = p
                        .extra
                        .get("models")
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    for id in &ids {
                        let (catalog_cw, catalog_max, catalog_cap) = catalog
                            .get(id)
                            .map(|r| {
                                (
                                    r.context_window,
                                    r.max_output_tokens,
                                    r.capabilities.as_ref(),
                                )
                            })
                            .unwrap_or((None, None, None));
                        let cw = catalog_cw.or(fallback_cw);
                        let max_tokens = catalog_max.or(fallback_max);
                        if cw.is_none() && max_tokens.is_none() && catalog_cap.is_none() {
                            continue;
                        }
                        let entry = models
                            .entry(id.clone())
                            .or_insert_with(|| serde_json::json!({ "name": id }));
                        if !entry.is_object() {
                            *entry = serde_json::json!({ "name": id });
                        }
                        let obj = entry.as_object_mut().expect("entry is object");
                        obj.entry("name".to_string())
                            .or_insert_with(|| serde_json::json!(id));
                        if cw.is_some() || max_tokens.is_some() {
                            let limit = obj
                                .entry("limit".to_string())
                                .or_insert_with(|| serde_json::json!({}));
                            if !limit.is_object() {
                                *limit = serde_json::json!({});
                            }
                            let limit_obj = limit.as_object_mut().expect("limit is object");
                            if let Some(cw) = cw {
                                if !has_positive_u64(limit_obj, "context") {
                                    limit_obj.insert("context".to_string(), serde_json::json!(cw));
                                }
                            }
                            if let Some(max_tokens) = max_tokens {
                                if !has_positive_u64(limit_obj, "output") {
                                    limit_obj.insert(
                                        "output".to_string(),
                                        serde_json::json!(max_tokens),
                                    );
                                }
                            }
                        }
                        if let Some(cap) = catalog_cap {
                            if !obj.contains_key("reasoning") {
                                if let Some(supported) = cap.supported {
                                    obj.insert(
                                        "reasoning".to_string(),
                                        serde_json::json!(supported),
                                    );
                                }
                            }
                            let effective_reasoning =
                                obj.get("reasoning").and_then(|v| v.as_bool());
                            if effective_reasoning != Some(false)
                                && !obj.contains_key("reasoning_options")
                            {
                                if let Some(opts) = cap.opencode_reasoning_options() {
                                    obj.insert(
                                        "reasoning_options".to_string(),
                                        serde_json::Value::Array(opts),
                                    );
                                }
                            }
                        }
                    }
                    extra.insert("models".to_string(), serde_json::Value::Object(models));
                }
                ToolKind::Codex if fallback_cw.is_none() => {
                    if let Some(active) = active_id {
                        if let Some(cw) = catalog.get(active).and_then(|r| r.context_window) {
                            extra.insert("context_window".to_string(), serde_json::json!(cw));
                        }
                    }
                }
                _ => {}
            }
        }

        if is_pi {
            if let Some(auto_compat) = crate::model_capability::infer_pi_chat_compat(
                p.base_url.as_deref(),
                p.protocol,
                &effective_api,
                has_confirmed_reasoning,
            ) {
                let mut merged_compat = p
                    .extra
                    .get("compat")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let is_unknown_openai_fallback =
                    auto_compat.get("thinkingFormat").and_then(|v| v.as_str()) == Some("openai")
                        && merged_compat.contains_key("thinkingFormat");
                if !is_unknown_openai_fallback {
                    merge_missing(&mut merged_compat, &auto_compat);
                }
                if !merged_compat.is_empty() {
                    extra.insert(
                        "compat".to_string(),
                        serde_json::Value::Object(merged_compat),
                    );
                }
            }
        }

        p.extra = serde_json::Value::Object(extra);
        Ok(p)
    }

    /// Before the first switch: if the tool has no `imported` snapshot, capture the
    /// current live config as the `imported` snapshot.
    pub fn ensure_imported(&self, tool: ToolKind) -> Result<()> {
        if self.db.get(tool, "imported")?.is_some() {
            return Ok(());
        }
        let _ = self.import(tool)?;
        Ok(())
    }

    /// Manual import: overwrite-update the `imported` snapshot.
    pub fn import(&self, tool: ToolKind) -> Result<Option<Provider>> {
        match self.adapter(tool).read_current()? {
            Some((mut p, key)) => {
                p.id = "imported".to_string();
                p.key_ref = format!("xfade/{}/imported", tool.as_str());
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
