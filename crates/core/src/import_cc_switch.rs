use crate::error::{CoreError, Result};
use crate::models::{Provider, ProviderProtocol, ToolKind};
use crate::service::Core;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Default database filename used by CC Switch.
pub const CC_SWITCH_DB_FILENAME: &str = "cc-switch.db";

/// Outcome for a single row discovered in a CC Switch database.
///
/// Intentionally never stores raw API keys (not even truncated prefixes).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CcSwitchImportEntry {
    pub tool: Option<ToolKind>,
    pub app_type: String,
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    pub base_url: Option<String>,
    pub protocol: Option<ProviderProtocol>,
    pub model_slots: Vec<String>,
    pub has_key: bool,
    /// `"imported"`, `"would_import"`, or `"skipped"`.
    pub status: String,
    pub note: Option<String>,
}

/// Summary report returned by [`import_cc_switch`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CcSwitchImportReport {
    pub source_db: PathBuf,
    pub dry_run: bool,
    pub entries: Vec<CcSwitchImportEntry>,
}

impl CcSwitchImportReport {
    pub fn imported_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.status == "imported" || e.status == "would_import")
            .count()
    }

    pub fn skipped_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.status == "skipped")
            .count()
    }

    pub fn keys_migrated_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| (e.status == "imported" || e.status == "would_import") && e.has_key)
            .count()
    }
}

/// Candidate locations checked during automatic discovery.
pub fn candidate_db_paths(home: &Path) -> Vec<PathBuf> {
    let mut paths = vec![home.join(".cc-switch").join(CC_SWITCH_DB_FILENAME)];
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            paths.push(
                PathBuf::from(trimmed)
                    .join("cc-switch")
                    .join(CC_SWITCH_DB_FILENAME),
            );
        }
    }
    paths.push(
        home.join(".config")
            .join("cc-switch")
            .join(CC_SWITCH_DB_FILENAME),
    );
    // macOS Application Support fallback
    paths.push(
        home.join("Library")
            .join("Application Support")
            .join("cc-switch")
            .join(CC_SWITCH_DB_FILENAME),
    );
    // Windows AppData fallbacks
    if let Ok(appdata) = std::env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            paths.push(
                PathBuf::from(trimmed)
                    .join("cc-switch")
                    .join(CC_SWITCH_DB_FILENAME),
            );
        }
    }
    paths.push(
        home.join("AppData")
            .join("Roaming")
            .join("cc-switch")
            .join(CC_SWITCH_DB_FILENAME),
    );
    paths.push(
        home.join("AppData")
            .join("Local")
            .join("cc-switch")
            .join(CC_SWITCH_DB_FILENAME),
    );
    paths
}

/// Locate the CC Switch SQLite database file.
///
/// If `explicit` is supplied, accepts either the database file itself or a
/// directory containing `cc-switch.db`.
pub fn discover_cc_switch_db(home: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        let candidate = if path.is_dir() {
            path.join(CC_SWITCH_DB_FILENAME)
        } else {
            path.to_path_buf()
        };
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(CoreError::ConfigParse {
            path: candidate.display().to_string(),
            msg: "CC Switch SQLite database not found at specified --path".into(),
        });
    }

    let candidates = candidate_db_paths(home);
    for c in &candidates {
        if c.is_file() {
            return Ok(c.clone());
        }
    }
    Err(CoreError::ConfigParse {
        path: "cc-switch.db".into(),
        msg: format!(
            "could not find CC Switch database in standard locations (checked ~/.cc-switch/{CC_SWITCH_DB_FILENAME} and platform config dirs); pass --path <path>"
        ),
    })
}

/// Import providers and credentials from a CC Switch SQLite database into `core`.
///
/// The source database is opened strictly read-only. Extracted plaintext API
/// keys are stored directly into `core`'s configured `SecretStore` (OS keyring
/// / encrypted vault by default) and never written into `xfade.db`, logs, or
/// the returned report.
pub fn import_cc_switch(
    core: &Core,
    explicit_path: Option<&Path>,
    dry_run: bool,
) -> Result<CcSwitchImportReport> {
    let db_path = discover_cc_switch_db(core.home(), explicit_path)?;
    import_cc_switch_from_db(core, &db_path, dry_run)
}

pub fn import_cc_switch_from_db(
    core: &Core,
    db_path: &Path,
    dry_run: bool,
) -> Result<CcSwitchImportReport> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).map_err(|e| CoreError::ConfigParse {
        path: db_path.display().to_string(),
        msg: format!("failed to open CC Switch database read-only: {e}"),
    })?;

    let columns = read_table_columns(&conn, "providers")?;
    if !columns.contains("id")
        || !columns.contains("app_type")
        || !columns.contains("settings_config")
    {
        return Err(CoreError::ConfigParse {
            path: db_path.display().to_string(),
            msg: "CC Switch `providers` table is missing required columns (id, app_type, settings_config)".into(),
        });
    }

    let has_name = columns.contains("name");
    let sql = if has_name {
        "SELECT id, app_type, COALESCE(name, id), settings_config FROM providers ORDER BY app_type, id"
    } else {
        "SELECT id, app_type, id, settings_config FROM providers ORDER BY app_type, id"
    };

    let mut stmt = conn.prepare(sql).map_err(|e| CoreError::ConfigParse {
        path: db_path.display().to_string(),
        msg: format!("failed to query CC Switch providers table: {e}"),
    })?;

    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| CoreError::ConfigParse {
            path: db_path.display().to_string(),
            msg: format!("failed to read CC Switch providers rows: {e}"),
        })?;

    let mut used_ids: HashMap<ToolKind, HashSet<String>> = HashMap::new();
    for existing in core.list(None)? {
        used_ids
            .entry(existing.tool)
            .or_default()
            .insert(existing.id);
    }

    let mut entries = Vec::new();

    for row in rows {
        let (source_id, app_type, source_name, settings_raw) =
            row.map_err(|e| CoreError::ConfigParse {
                path: db_path.display().to_string(),
                msg: format!("failed to decode CC Switch provider row: {e}"),
            })?;

        let Some(tool) = map_app_type(&app_type) else {
            entries.push(CcSwitchImportEntry {
                tool: None,
                app_type: app_type.clone(),
                id: sanitize_id(&source_name, &source_id),
                source_id,
                source_name,
                base_url: None,
                protocol: None,
                model_slots: Vec::new(),
                has_key: false,
                status: "skipped".into(),
                note: Some(format!("unsupported app_type '{app_type}'")),
            });
            continue;
        };

        let parsed: Value = match serde_json::from_str(&settings_raw) {
            Ok(v) => v,
            Err(_) => {
                // Intentionally omit raw JSON / parse snippet to avoid leaking secrets.
                entries.push(CcSwitchImportEntry {
                    tool: Some(tool),
                    app_type,
                    id: sanitize_id(&source_name, &source_id),
                    source_id,
                    source_name,
                    base_url: None,
                    protocol: None,
                    model_slots: Vec::new(),
                    has_key: false,
                    status: "skipped".into(),
                    note: Some("invalid JSON in settings_config".into()),
                });
                continue;
            }
        };

        let extracted = extract_provider_fields(tool, &parsed);
        let base_id = sanitize_id(&source_name, &source_id);
        let id = unique_id(used_ids.entry(tool).or_default(), &base_id);

        if extracted.base_url.is_none() && extracted.api_key.is_none() {
            entries.push(CcSwitchImportEntry {
                tool: Some(tool),
                app_type,
                id,
                source_id,
                source_name,
                base_url: None,
                protocol: Some(extracted.protocol),
                model_slots: extracted.model_slots,
                has_key: false,
                status: "skipped".into(),
                note: Some("no base_url or API key found (official login entry?)".into()),
            });
            continue;
        }

        let has_key = extracted.api_key.is_some();
        let status = if dry_run {
            "would_import".to_string()
        } else {
            let mut provider = Provider::new(&id, tool, extracted.base_url.clone())
                .with_protocol(extracted.protocol);
            if !extracted.extra.is_empty() {
                provider.extra = Value::Object(extracted.extra);
            }
            core.add_provider(provider, extracted.api_key.as_deref())?;
            "imported".to_string()
        };

        entries.push(CcSwitchImportEntry {
            tool: Some(tool),
            app_type,
            id,
            source_id,
            source_name,
            base_url: extracted.base_url,
            protocol: Some(extracted.protocol),
            model_slots: extracted.model_slots,
            has_key,
            status,
            note: None,
        });
    }

    Ok(CcSwitchImportReport {
        source_db: db_path.to_path_buf(),
        dry_run,
        entries,
    })
}

fn read_table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| CoreError::ConfigParse {
            path: table.into(),
            msg: format!("failed to inspect CC Switch schema: {e}"),
        })?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| CoreError::ConfigParse {
            path: table.into(),
            msg: format!("failed to list CC Switch columns: {e}"),
        })?;
    let mut set = HashSet::new();
    for c in cols {
        set.insert(c.map_err(|e| CoreError::ConfigParse {
            path: table.into(),
            msg: format!("failed to read column name: {e}"),
        })?);
    }
    Ok(set)
}

fn map_app_type(app_type: &str) -> Option<ToolKind> {
    match app_type.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-code" | "claude_code" => Some(ToolKind::ClaudeCode),
        "codex" => Some(ToolKind::Codex),
        "opencode" | "open-code" | "open_code" => Some(ToolKind::OpenCode),
        "pi" => Some(ToolKind::Pi),
        "omp" | "oh-my-pi" | "oh_my_pi" => Some(ToolKind::OhMyPi),
        "aider" => Some(ToolKind::Aider),
        "cline" => Some(ToolKind::Cline),
        "hermes" => Some(ToolKind::Hermes),
        "openclaw" | "open-claw" | "open_claw" => Some(ToolKind::OpenClaw),
        "agy" | "antigravity" => Some(ToolKind::Agy),
        _ => None,
    }
}

struct ExtractedProvider {
    base_url: Option<String>,
    api_key: Option<String>,
    protocol: ProviderProtocol,
    extra: Map<String, Value>,
    model_slots: Vec<String>,
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn get_str_in(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = non_empty_str(obj.get(*k)) {
            return Some(s);
        }
    }
    None
}

fn extract_provider_fields(tool: ToolKind, settings: &Value) -> ExtractedProvider {
    let root = settings.as_object();
    let env = root.and_then(|o| o.get("env")).and_then(Value::as_object);
    let auth = root.and_then(|o| o.get("auth")).and_then(Value::as_object);
    let options = root
        .and_then(|o| o.get("options"))
        .and_then(Value::as_object);

    let mut base_url: Option<String> = None;
    let mut api_key: Option<String> = None;
    let mut extra = Map::new();
    let mut model_slots = Vec::new();
    let mut protocol = match tool {
        ToolKind::ClaudeCode => ProviderProtocol::Messages,
        ToolKind::Codex => ProviderProtocol::Responses,
        ToolKind::Agy => ProviderProtocol::Gemini,
        _ => ProviderProtocol::Chat,
    };

    if let Some(env_map) = env {
        base_url = get_str_in(
            env_map,
            &[
                "ANTHROPIC_BASE_URL",
                "OPENAI_BASE_URL",
                "GOOGLE_GEMINI_BASE_URL",
            ],
        );
        api_key = get_str_in(
            env_map,
            &[
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "GEMINI_API_KEY",
            ],
        );
        for (env_key, extra_key) in [
            ("ANTHROPIC_MODEL", "model"),
            ("MODEL", "model"),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "opus_model"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "sonnet_model"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "haiku_model"),
            ("CLAUDE_CODE_SUBAGENT_MODEL", "subagent_model"),
        ] {
            if !extra.contains_key(extra_key) {
                if let Some(val) = non_empty_str(env_map.get(env_key)) {
                    model_slots.push(format!("{extra_key}={val}"));
                    extra.insert(extra_key.into(), Value::String(val));
                }
            }
        }
    }

    if let Some(auth_map) = auth {
        if api_key.is_none() {
            api_key = get_str_in(
                auth_map,
                &[
                    "OPENAI_API_KEY",
                    "ANTHROPIC_API_KEY",
                    "ANTHROPIC_AUTH_TOKEN",
                    "api_key",
                    "apiKey",
                ],
            );
        }
    }

    // Codex stores TOML under `settings_config.config`
    if let Some(toml_str) = root.and_then(|o| o.get("config")).and_then(Value::as_str) {
        if let Ok(doc) = toml::from_str::<toml::Value>(toml_str) {
            if !extra.contains_key("model") {
                if let Some(m) = doc
                    .get("model")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    model_slots.push(format!("model={m}"));
                    extra.insert("model".into(), Value::String(m.to_string()));
                }
            }
            if let Some(providers) = doc.get("model_providers").and_then(toml::Value::as_table) {
                let active_key = doc
                    .get("model_provider")
                    .and_then(toml::Value::as_str)
                    .and_then(|k| providers.get(k));
                let target = active_key.or_else(|| providers.values().next());
                if let Some(tbl) = target.and_then(toml::Value::as_table) {
                    if base_url.is_none() {
                        base_url = tbl
                            .get("base_url")
                            .and_then(toml::Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if let Some(wire) = tbl.get("wire_api").and_then(toml::Value::as_str) {
                        protocol = match wire.trim().to_ascii_lowercase().as_str() {
                            "chat" => ProviderProtocol::Chat,
                            "responses" => ProviderProtocol::Responses,
                            _ => protocol,
                        };
                    }
                }
            }
        }
    }

    if let Some(opt_map) = options {
        if base_url.is_none() {
            base_url = get_str_in(opt_map, &["baseURL", "base_url", "apiBase", "api_base"]);
        }
        if api_key.is_none() {
            api_key = get_str_in(opt_map, &["apiKey", "api_key", "authToken", "auth_token"]);
        }
    }

    if let Some(root_map) = root {
        if base_url.is_none() {
            base_url = get_str_in(
                root_map,
                &[
                    "base_url",
                    "baseUrl",
                    "baseURL",
                    "api_base",
                    "ANTHROPIC_BASE_URL",
                    "OPENAI_BASE_URL",
                ],
            );
        }
        if api_key.is_none() {
            api_key = get_str_in(
                root_map,
                &[
                    "api_key",
                    "apiKey",
                    "auth_token",
                    "authToken",
                    "OPENAI_API_KEY",
                    "ANTHROPIC_API_KEY",
                    "ANTHROPIC_AUTH_TOKEN",
                ],
            );
        }
        if !extra.contains_key("model") {
            if let Some(m) = get_str_in(root_map, &["model", "defaultModel", "default_model"]) {
                model_slots.push(format!("model={m}"));
                extra.insert("model".into(), Value::String(m));
            }
        }

        // OpenCode-style nested `provider.<id>.options.{baseURL,apiKey}`
        if base_url.is_none() || api_key.is_none() {
            if let Some(providers) = root_map.get("provider").and_then(Value::as_object) {
                if let Some(first) = providers.values().find_map(Value::as_object) {
                    if let Some(opts) = first.get("options").and_then(Value::as_object) {
                        if base_url.is_none() {
                            base_url = get_str_in(opts, &["baseURL", "base_url"]);
                        }
                        if api_key.is_none() {
                            api_key = get_str_in(opts, &["apiKey", "api_key"]);
                        }
                    }
                    if !extra.contains_key("model") {
                        if let Some(models) = first.get("models").and_then(Value::as_object) {
                            if let Some(model_id) = models.keys().next() {
                                model_slots.push(format!("model={model_id}"));
                                extra.insert("model".into(), Value::String(model_id.clone()));
                            }
                        }
                    }
                }
            }
        }
    }

    if tool == ToolKind::ClaudeCode {
        if let Some(u) = base_url.as_deref() {
            if u.contains("/v1") && !u.contains("anthropic") {
                protocol = ProviderProtocol::Chat;
            }
        }
    }

    ExtractedProvider {
        base_url,
        api_key,
        protocol,
        extra,
        model_slots,
    }
}

fn sanitize_id(name: &str, fallback_id: &str) -> String {
    let raw = if name.trim().is_empty() {
        fallback_id
    } else {
        name.trim()
    };
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace() || ch == '.')
            && !out.is_empty()
            && !prev_dash
        {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if !trimmed.is_empty() {
        trimmed.to_string()
    } else {
        let mut fb = String::new();
        for ch in fallback_id.chars() {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                fb.push(ch.to_ascii_lowercase());
            }
            if fb.len() >= 32 {
                break;
            }
        }
        if fb.is_empty() {
            "cc-switch".into()
        } else {
            format!("cc-{fb}")
        }
    }
}

fn unique_id(used: &mut HashSet<String>, base: &str) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::secrets::{MockStore, SecretStore};
    use std::sync::Arc;

    fn make_synthetic_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE providers (
                id TEXT NOT NULL,
                app_type TEXT NOT NULL,
                name TEXT,
                settings_config TEXT NOT NULL,
                is_current BOOLEAN DEFAULT 0,
                PRIMARY KEY (id, app_type)
            );",
        )
        .unwrap();

        let claude_cfg = serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.anthropic.com",
                "ANTHROPIC_AUTH_TOKEN": "sk-claude-secret-DO-NOT-LEAK",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-4-6",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-4-6",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-haiku-4-5"
            }
        });
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["p1", "claude", "Anthropic Main", claude_cfg.to_string()],
        )
        .unwrap();

        let codex_cfg = serde_json::json!({
            "auth": { "OPENAI_API_KEY": "sk-codex-secret-DO-NOT-LEAK" },
            "config": "model = \"gpt-5\"\nmodel_provider = \"relay\"\n\n[model_providers.relay]\nbase_url = \"https://codex.example.com/v1\"\nwire_api = \"responses\"\n"
        });
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["p2", "codex", "Codex Relay", codex_cfg.to_string()],
        )
        .unwrap();

        let opencode_cfg = serde_json::json!({
            "provider": {
                "custom": {
                    "options": {
                        "baseURL": "https://oc.example.com/v1",
                        "apiKey": "sk-opencode-secret-DO-NOT-LEAK"
                    },
                    "models": {
                        "deepseek-chat": {}
                    }
                }
            }
        });
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                "p3",
                "opencode",
                "OpenCode Custom",
                opencode_cfg.to_string()
            ],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["p4", "gemini", "Unsupported Gemini", "{}"],
        )
        .unwrap();
    }

    #[test]
    fn dry_run_and_real_import_keep_keys_out_of_report_and_db() {
        let dir = tempfile::tempdir().unwrap();
        let cc_dir = dir.path().join(".cc-switch");
        std::fs::create_dir_all(&cc_dir).unwrap();
        let db_path = cc_dir.join(CC_SWITCH_DB_FILENAME);
        make_synthetic_db(&db_path);

        let secrets = Arc::new(MockStore::default());
        let core =
            Core::with_paths(dir.path(), &dir.path().join("xfade-data"), secrets.clone()).unwrap();

        // Dry run discovers and reports zero mutations
        let dry = import_cc_switch(&core, None, true).unwrap();
        assert_eq!(dry.imported_count(), 3);
        assert_eq!(dry.skipped_count(), 1);
        assert_eq!(dry.keys_migrated_count(), 3);
        let dry_json = serde_json::to_string(&dry).unwrap();
        assert!(!dry_json.contains("DO-NOT-LEAK"));
        assert!(core.list(None).unwrap().is_empty());

        // Real import writes providers + stores secrets in SecretStore only
        let real = import_cc_switch(&core, None, false).unwrap();
        assert_eq!(real.imported_count(), 3);
        assert_eq!(real.skipped_count(), 1);
        let real_json = serde_json::to_string(&real).unwrap();
        assert!(!real_json.contains("DO-NOT-LEAK"));

        let providers = core.list(None).unwrap();
        assert_eq!(providers.len(), 3);

        let claude = providers
            .iter()
            .find(|p| p.tool == ToolKind::ClaudeCode)
            .unwrap();
        assert_eq!(claude.protocol, ProviderProtocol::Messages);
        assert_eq!(
            claude.extra.get("opus_model").and_then(Value::as_str),
            Some("claude-opus-4-6")
        );
        assert_eq!(
            secrets.get(&claude.key_ref).unwrap(),
            "sk-claude-secret-DO-NOT-LEAK"
        );

        let codex = providers
            .iter()
            .find(|p| p.tool == ToolKind::Codex)
            .unwrap();
        assert_eq!(codex.protocol, ProviderProtocol::Responses);
        assert_eq!(
            codex.base_url.as_deref(),
            Some("https://codex.example.com/v1")
        );
        assert_eq!(
            codex.extra.get("model").and_then(Value::as_str),
            Some("gpt-5")
        );
        assert_eq!(
            secrets.get(&codex.key_ref).unwrap(),
            "sk-codex-secret-DO-NOT-LEAK"
        );

        let oc = providers
            .iter()
            .find(|p| p.tool == ToolKind::OpenCode)
            .unwrap();
        assert_eq!(oc.base_url.as_deref(), Some("https://oc.example.com/v1"));
        assert_eq!(
            secrets.get(&oc.key_ref).unwrap(),
            "sk-opencode-secret-DO-NOT-LEAK"
        );

        // Verify xfade.db raw bytes contain zero plaintext API keys
        let db_bytes = std::fs::read(dir.path().join("xfade-data/xfade.db")).unwrap();
        let db_lossy = String::from_utf8_lossy(&db_bytes);
        assert!(!db_lossy.contains("sk-claude-secret-DO-NOT-LEAK"));
        assert!(!db_lossy.contains("sk-codex-secret-DO-NOT-LEAK"));
        assert!(!db_lossy.contains("sk-opencode-secret-DO-NOT-LEAK"));
    }

    #[test]
    fn handles_invalid_json_without_leaking_secret() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cc-switch.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE providers (
                id TEXT NOT NULL,
                app_type TEXT NOT NULL,
                settings_config TEXT NOT NULL,
                PRIMARY KEY (id, app_type)
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (id, app_type, settings_config) VALUES (?1, ?2, ?3)",
            rusqlite::params!["bad", "claude", "{broken sk-super-secret-leak"],
        )
        .unwrap();

        let secrets = Arc::new(MockStore::default());
        let core = Core::with_paths(dir.path(), &dir.path().join("xfade-data"), secrets).unwrap();
        let report = import_cc_switch(&core, Some(&db_path), false).unwrap();
        assert_eq!(report.skipped_count(), 1);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("sk-super-secret-leak"));
    }
}
