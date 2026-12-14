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
        json!({"env": {"ANTHROPIC_BASE_URL": "https://relay", "ANTHROPIC_AUTH_TOKEN": "sk-old"}})
            .to_string(),
    )
    .unwrap();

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
        &std::fs::read_to_string(dir.path().join("home/.config/opencode/opencode.json")).unwrap(),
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

#[test]
fn use_provider_preserves_custom_failover_chain_override_and_protocol() {
    let (_dir, core) = setup();
    for id in ["p1", "p2", "p3"] {
        core.add_provider(
            Provider::new(
                id,
                ToolKind::ClaudeCode,
                Some(format!("https://{id}.example/v1")),
            ),
            Some("sk-test"),
        )
        .unwrap();
    }

    // Configure a custom failover chain with model_override and non-default target_protocol.
    core.db()
        .set_tool_routes(
            "claude",
            &["p1".to_string(), "p2".to_string()],
            Some("claude-sonnet-4"),
            "messages",
        )
        .unwrap();

    // Switching to p2 promotes p2 to primary while preserving p1 fallback, override, and protocol.
    core.use_provider(ToolKind::ClaudeCode, "p2", false)
        .unwrap();
    let (routes, ovr, proto) = core.db().get_tool_routes("claude").unwrap().unwrap();
    assert_eq!(routes, vec!["p2".to_string(), "p1".to_string()]);
    assert_eq!(ovr.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(proto, "messages");

    // Switching to p3 promotes p3 ahead of existing failover chain.
    core.use_provider(ToolKind::ClaudeCode, "p3", false)
        .unwrap();
    let (routes, ovr, proto) = core.db().get_tool_routes("claude").unwrap().unwrap();
    assert_eq!(
        routes,
        vec!["p3".to_string(), "p2".to_string(), "p1".to_string()]
    );
    assert_eq!(ovr.as_deref(), Some("claude-sonnet-4"));
    assert_eq!(proto, "messages");

    // Single-route with custom override/protocol switches primary without inventing a fallback.
    core.db()
        .set_tool_routes("claude", &["p1".to_string()], Some("custom-m"), "responses")
        .unwrap();
    core.use_provider(ToolKind::ClaudeCode, "p2", false)
        .unwrap();
    let (routes, ovr, proto) = core.db().get_tool_routes("claude").unwrap().unwrap();
    assert_eq!(routes, vec!["p2".to_string()]);
    assert_eq!(ovr.as_deref(), Some("custom-m"));
    assert_eq!(proto, "responses");

    // Stale/deleted provider IDs in tool_routes are pruned when switching.
    core.db()
        .set_tool_routes(
            "claude",
            &[
                "p1".to_string(),
                "ghost-deleted".to_string(),
                "p2".to_string(),
            ],
            None,
            "chat",
        )
        .unwrap();
    core.use_provider(ToolKind::ClaudeCode, "p2", false)
        .unwrap();
    let (routes, _, _) = core.db().get_tool_routes("claude").unwrap().unwrap();
    assert_eq!(routes, vec!["p2".to_string(), "p1".to_string()]);
}

#[test]
fn update_provider_preserves_original_capture_keys_when_caller_overwrites_extra() {
    let (_dir, core) = setup();
    let mut p = Provider::new("p1", ToolKind::Codex, Some("https://gw.example/v1".into()));
    p.extra = json!({
        "model": "gpt-5",
        "_original_model": "o3",
        "_original_context_window": 200000
    });
    core.add_provider(p, Some("sk-1")).unwrap();

    // Simulate a caller (e.g. GUI form) overwriting `extra` without `_original_*`.
    let mut updated = Provider::new("p1", ToolKind::Codex, Some("https://gw2.example/v1".into()));
    updated.extra = json!({ "model": "gpt-5-mini" });
    core.update_provider(&updated, None).unwrap();

    let stored = core.db().get(ToolKind::Codex, "p1").unwrap().unwrap();
    assert_eq!(stored.extra["model"], "gpt-5-mini");
    assert_eq!(stored.extra["_original_model"], "o3");
    assert_eq!(stored.extra["_original_context_window"], 200000);
}

#[test]
fn visible_tools_auto_mode_tracks_providers_and_other_config_saves_preserve_none() {
    let (dir, core) = setup();
    let cfg_path = dir.path().join("data").join("config.json");

    // Out of the box: auto mode shows Claude Code and Codex without creating config.json.
    assert_eq!(core.config().visible_tool_kinds(), None);
    assert_eq!(
        core.visible_tools().unwrap(),
        vec![ToolKind::ClaudeCode, ToolKind::Codex]
    );

    // Configuring a provider for Cline automatically includes Cline.
    let mut cline_p = input("c1");
    cline_p.tool = ToolKind::Cline;
    cline_p.base_url = Some("https://cline.example/v1".into());
    cline_p.api_key = Some("sk-cline".into());
    core.add_provider_from_input(cline_p).unwrap();
    assert_eq!(
        core.visible_tools().unwrap(),
        vec![ToolKind::ClaudeCode, ToolKind::Codex, ToolKind::Cline]
    );

    // Other global config writes must never freeze auto mode into config.json.
    core.update_config(Some("file"), Some("https://g.example"), Some("m1"), None)
        .unwrap();
    core.set_keychain_allow_all(false).unwrap();
    core.set_require_client_token(true).unwrap();
    core.set_ttft_timeout_secs(Some(45)).unwrap();
    core.set_idle_timeout_secs(Some(30)).unwrap();
    let raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(
        !raw.contains("visible_tools"),
        "other Config::save calls must not persist visible_tools:\n{raw}"
    );
    assert_eq!(core.config().visible_tool_kinds(), None);

    // Removing the last Cline provider drops Cline in auto mode.
    core.remove(ToolKind::Cline, "c1").unwrap();
    assert_eq!(
        core.visible_tools().unwrap(),
        vec![ToolKind::ClaudeCode, ToolKind::Codex]
    );

    // Explicit selection stays fixed even when new tools gain providers.
    core.update_visible_tools(&[ToolKind::ClaudeCode]).unwrap();
    let mut agy_p = input("a1");
    agy_p.tool = ToolKind::Agy;
    agy_p.base_url = Some("https://agy.example/v1".into());
    agy_p.api_key = Some("sk-agy".into());
    core.add_provider_from_input(agy_p).unwrap();
    assert_eq!(core.visible_tools().unwrap(), vec![ToolKind::ClaudeCode]);

    // Explicit empty selection is distinct from auto mode.
    core.update_visible_tools(&[]).unwrap();
    assert_eq!(core.config().visible_tool_kinds(), Some(Vec::new()));
    assert_eq!(core.visible_tools().unwrap(), Vec::new());

    // Resetting restores auto mode and removes visible_tools from config.json.
    core.reset_visible_tools().unwrap();
    assert_eq!(core.config().visible_tool_kinds(), None);
    let raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(!raw.contains("visible_tools"), "{raw}");
    assert_eq!(
        core.visible_tools().unwrap(),
        vec![ToolKind::ClaudeCode, ToolKind::Codex, ToolKind::Agy]
    );
}

#[test]
fn default_tool_picks_first_configured_in_canonical_order_or_claude() {
    let (_dir, core) = setup();
    assert_eq!(core.default_tool().unwrap(), ToolKind::ClaudeCode);

    let mut cline_p = input("c1");
    cline_p.tool = ToolKind::Cline;
    cline_p.base_url = Some("https://cline.example/v1".into());
    cline_p.api_key = Some("sk-cline".into());
    core.add_provider_from_input(cline_p).unwrap();
    assert_eq!(core.default_tool().unwrap(), ToolKind::Cline);

    let mut codex_p = input("cx1");
    codex_p.tool = ToolKind::Codex;
    codex_p.base_url = Some("https://codex.example/v1".into());
    codex_p.api_key = Some("sk-codex".into());
    core.add_provider_from_input(codex_p).unwrap();
    assert_eq!(core.default_tool().unwrap(), ToolKind::Codex);
}
