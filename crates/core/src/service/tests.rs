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
fn catalog_limits_do_not_cross_provider_scope() {
    use crate::store::db::ModelCatalogEntry;
    let (_dir, core) = setup();
    let mut pi = Provider::new("office", ToolKind::Pi, Some("https://a.example/v1".into()));
    pi.extra = json!({"model": "shared"});
    let mut codex = Provider::new(
        "office",
        ToolKind::Codex,
        Some("https://b.example/v1".into()),
    );
    codex.extra = json!({"model": "shared"});
    for (provider, limit) in [(&pi, 1_000_000), (&codex, 128_000)] {
        core.db()
            .upsert_provider_catalog_entries(
                provider,
                &[ModelCatalogEntry {
                    id: "shared".into(),
                    context_window: Some(limit),
                    max_output_tokens: Some(32_000),
                    capabilities: None,
                }],
            )
            .unwrap();
    }
    let enriched = core.enrich_model_metadata(pi.clone()).unwrap();
    assert_eq!(enriched.extra["models"][0]["contextWindow"], 1_000_000);
    let enriched = core.enrich_model_metadata(codex.clone()).unwrap();
    assert_eq!(enriched.extra["context_window"], 128_000);
    let mut other_endpoint = pi.clone();
    other_endpoint.base_url = codex.base_url.clone();
    let mut other_tool = pi.clone();
    other_tool.tool = ToolKind::Codex;
    let mut other_protocol = pi.clone();
    other_protocol.protocol = ProviderProtocol::Messages;
    let mut other_id = pi.clone();
    other_id.id = "other".into();
    for provider in [other_endpoint, other_tool, other_protocol, other_id] {
        let original = provider.extra.clone();
        assert_eq!(
            core.enrich_model_metadata(provider).unwrap().extra,
            original
        );
    }
    pi.extra = json!({"model": "shared", "models": [{"id": "shared", "contextWindow": 200_000, "maxTokens": 16_000}]});
    let explicit = core.enrich_model_metadata(pi).unwrap();
    assert_eq!(explicit.extra["models"][0]["contextWindow"], 200_000);
    assert_eq!(explicit.extra["models"][0]["maxTokens"], 16_000);
}

#[tokio::test]
async fn catalog_refresh_persists_every_tool_and_endpoint_scope() {
    let (_dir, core) = setup();
    let mut endpoints = Vec::new();
    let mut servers = Vec::new();
    for limit in [1_000_000_u32, 128_000] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route("/v1/models", axum::routing::get(move || async move {
            axum::Json(json!({"data": [{"id": "shared", "context_window": limit, "max_output_tokens": 32_000}]}))
        }));
        servers.push(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }));
        endpoints.push(format!("http://{address}/v1"));
    }
    let mut providers = Vec::new();
    for (tool, index) in [
        (ToolKind::Pi, 0),
        (ToolKind::Codex, 1),
        (ToolKind::OpenCode, 0),
    ] {
        let p = Provider::new("office", tool, Some(endpoints[index].clone()));
        core.add_provider(p.clone(), Some("test")).unwrap();
        providers.push((p, if index == 0 { 1_000_000 } else { 128_000 }));
    }
    let report = core.refresh_provider_catalog(Some("office")).await.unwrap();
    assert_eq!(report.total_models, 1);
    assert_eq!(report.providers.len(), 1);
    assert!(report.providers[0].error.is_none(), "{report:?}");
    for (provider, expected) in providers {
        let rows = core.db().list_provider_model_catalog(&provider).unwrap();
        assert_eq!(rows.len(), 1, "{}", provider.tool);
        assert_eq!(rows[0].context_window, Some(expected));
        assert_eq!(rows[0].max_output_tokens, Some(32_000));
    }
    for server in servers {
        server.abort();
    }
}

#[test]
fn model_limits_do_not_survive_switch_to_another_provider() {
    for (tool, with_model) in [
        (ToolKind::Pi, true),
        (ToolKind::Pi, false),
        (ToolKind::OhMyPi, true),
        (ToolKind::OhMyPi, false),
        (ToolKind::OpenClaw, true),
    ] {
        let (dir, core) = setup();
        let mut a = Provider::new("a", tool, Some("https://a.example/v1".into()));
        a.extra = json!({
            "model": "shared",
            "models": [{"id": "shared", "name": "Friendly", "reasoning": true}],
            "context_window": 1_000_000,
            "max_tokens": 128_000
        });
        core.add_provider(a, Some("test")).unwrap();
        core.use_provider(tool, "a", true).unwrap();
        let mut b = Provider::new("b", tool, Some("https://b.example/v1".into()));
        b.extra = if with_model {
            json!({"model": "shared"})
        } else {
            json!({})
        };
        core.add_provider(b, Some("test")).unwrap();
        core.use_provider(tool, "b", true).unwrap();
        core.use_provider(tool, "b", true).unwrap();
        let (path, pointer) = match tool {
            ToolKind::Pi => ("home/.pi/agent/models.json", "/providers/xfade/models/0"),
            ToolKind::OhMyPi => ("home/.omp/agent/models.yml", "/providers/xfade/models/0"),
            ToolKind::OpenClaw => (
                "home/.openclaw/openclaw.json",
                "/models/providers/xfade/models/0",
            ),
            _ => unreachable!(),
        };
        let raw = std::fs::read_to_string(dir.path().join(path)).unwrap();
        let doc: serde_json::Value = if tool == ToolKind::OhMyPi {
            serde_yaml::from_str(&raw).unwrap()
        } else {
            serde_json::from_str(&raw).unwrap()
        };
        let model = doc.pointer(pointer).unwrap();
        assert!(model.get("contextWindow").is_none(), "{tool}: {model}");
        assert!(model.get("maxTokens").is_none(), "{tool}: {model}");
        assert!(model.get("reasoning").is_none(), "{tool}: {model}");
        assert!(model.get("thinkingLevelMap").is_none(), "{tool}: {model}");
        assert_eq!(model["name"], "Friendly");
    }
}

#[test]
fn cline_active_limits_match_explicit_model_limits() {
    use crate::store::db::ModelCatalogEntry;
    for catalog in [false, true] {
        let (dir, core) = setup();
        let mut p = Provider::new(
            "office",
            ToolKind::Cline,
            Some("https://gw.example/v1".into()),
        );
        p.extra = json!({
            "model": "shared",
            "model_list": ["plain"],
            "models": [{"id": "shared", "contextWindow": 200_000, "maxTokens": 32_000}]
        });
        core.add_provider(p.clone(), Some("test")).unwrap();
        if catalog {
            core.db()
                .upsert_provider_catalog_entries(
                    &p,
                    &[ModelCatalogEntry {
                        id: "shared".into(),
                        context_window: Some(1_000_000),
                        max_output_tokens: Some(128_000),
                        capabilities: None,
                    }],
                )
                .unwrap();
        }
        core.use_provider(ToolKind::Cline, "office", true).unwrap();
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("home/.cline/data/settings/providers.json"))
                .unwrap(),
        )
        .unwrap();
        let models: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("home/.cline/data/settings/models.json"))
                .unwrap(),
        )
        .unwrap();
        let active = &settings["providers"]["openai-compatible"]["settings"];
        let entry = &models["providers"]["openai-compatible"]["models"]["shared"];
        assert_eq!(active["contextWindow"], 200_000);
        assert_eq!(active["maxTokens"], 32_000);
        assert_eq!(active["contextWindow"], entry["contextWindow"]);
        assert_eq!(active["maxTokens"], entry["maxTokens"]);
        let plain = &models["providers"]["openai-compatible"]["models"]["plain"];
        assert!(plain.get("contextWindow").is_none());
        assert!(plain.get("maxTokens").is_none());
    }
}

#[test]
fn pi_use_provider_writes_catalog_limits_into_models_json() {
    use crate::store::db::ModelCatalogEntry;

    let (dir, core) = setup();
    write_initial_pi(&dir);
    let mut p = Provider::new("office", ToolKind::Pi, Some("https://gw.example/v1".into()));
    p.extra = json!({
        "model": "claude-sonnet-5-5",
        "model_list": ["gemini-4-hydrogen", "claude-sonnet-5-5"]
    });
    core.add_provider(p.clone(), Some("sk-test")).unwrap();
    core.db()
        .upsert_provider_catalog_entries(
            &p,
            &[
                ModelCatalogEntry {
                    id: "claude-sonnet-5-5".into(),
                    context_window: Some(1_000_000),
                    max_output_tokens: Some(128_000),
                    capabilities: None,
                },
                ModelCatalogEntry {
                    id: "gemini-4-hydrogen".into(),
                    context_window: Some(1_000_000),
                    max_output_tokens: Some(64_000),
                    capabilities: None,
                },
            ],
        )
        .unwrap();

    core.use_provider(ToolKind::Pi, "office", true).unwrap();

    let raw = std::fs::read_to_string(dir.path().join("home/.pi/agent/models.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let models = doc["providers"]["xfade"]["models"].as_array().unwrap();
    assert_eq!(models[0]["id"], "claude-sonnet-5-5");
    assert_eq!(models[0]["contextWindow"], 1_000_000);
    assert_eq!(models[0]["maxTokens"], 128_000);
    assert_eq!(models[1]["id"], "gemini-4-hydrogen");
    assert_eq!(models[1]["contextWindow"], 1_000_000);
    assert_eq!(models[1]["maxTokens"], 64_000);
}

#[test]
fn use_provider_writes_catalog_limits_for_omp_openclaw_opencode_cline_and_codex() {
    use crate::store::db::ModelCatalogEntry;

    let (dir, core) = setup();
    let entries = vec![
        ModelCatalogEntry {
            id: "claude-sonnet-5-5".into(),
            context_window: Some(1_000_000),
            max_output_tokens: Some(128_000),
            capabilities: None,
        },
        ModelCatalogEntry {
            id: "gemini-4-hydrogen".into(),
            context_window: Some(512_000),
            max_output_tokens: Some(64_000),
            capabilities: None,
        },
    ];
    for tool in [
        ToolKind::OhMyPi,
        ToolKind::OpenClaw,
        ToolKind::OpenCode,
        ToolKind::Cline,
        ToolKind::Codex,
    ] {
        let p = Provider::new("office", tool, Some("https://gw.example/v1".into()));
        core.db()
            .upsert_provider_catalog_entries(&p, &entries)
            .unwrap();
    }

    // OMP
    let mut omp_p = Provider::new(
        "office",
        ToolKind::OhMyPi,
        Some("https://gw.example/v1".into()),
    );
    omp_p.extra = json!({
        "model": "claude-sonnet-5-5",
        "model_list": ["gemini-4-hydrogen"]
    });
    core.add_provider(omp_p, Some("sk-test")).unwrap();
    core.use_provider(ToolKind::OhMyPi, "office", true).unwrap();
    let omp_raw = std::fs::read_to_string(dir.path().join("home/.omp/agent/models.yml")).unwrap();
    let omp_doc: serde_json::Value = serde_yaml::from_str(&omp_raw).unwrap();
    let omp_models = omp_doc["providers"]["xfade"]["models"].as_array().unwrap();
    assert_eq!(omp_models[0]["contextWindow"], 1_000_000);
    assert_eq!(omp_models[0]["maxTokens"], 128_000);
    assert_eq!(omp_models[1]["contextWindow"], 512_000);
    assert_eq!(omp_models[1]["maxTokens"], 64_000);

    // OpenClaw
    let mut claw_p = Provider::new(
        "office",
        ToolKind::OpenClaw,
        Some("https://gw.example/v1".into()),
    );
    claw_p.extra = json!({
        "model": "claude-sonnet-5-5",
        "model_list": ["gemini-4-hydrogen"]
    });
    core.add_provider(claw_p, Some("sk-test")).unwrap();
    core.use_provider(ToolKind::OpenClaw, "office", true)
        .unwrap();
    let claw_raw =
        std::fs::read_to_string(dir.path().join("home/.openclaw/openclaw.json")).unwrap();
    let claw_doc: serde_json::Value = serde_json::from_str(&claw_raw).unwrap();
    let claw_models = claw_doc["models"]["providers"]["xfade"]["models"]
        .as_array()
        .unwrap();
    assert_eq!(claw_models[0]["contextWindow"], 1_000_000);
    assert_eq!(claw_models[0]["maxTokens"], 128_000);
    assert_eq!(claw_models[1]["contextWindow"], 512_000);
    assert_eq!(claw_models[1]["maxTokens"], 64_000);

    // OpenCode
    let mut oc_p = Provider::new(
        "office",
        ToolKind::OpenCode,
        Some("https://gw.example/v1".into()),
    );
    oc_p.extra = json!({
        "model": "claude-sonnet-5-5",
        "model_list": ["gemini-4-hydrogen"]
    });
    core.add_provider(oc_p, Some("sk-test")).unwrap();
    core.use_provider(ToolKind::OpenCode, "office", true)
        .unwrap();
    let oc_raw =
        std::fs::read_to_string(dir.path().join("home/.config/opencode/opencode.json")).unwrap();
    let oc_doc: serde_json::Value = serde_json::from_str(&oc_raw).unwrap();
    let oc_models = &oc_doc["provider"]["office"]["models"];
    assert_eq!(
        oc_models["claude-sonnet-5-5"]["limit"]["context"],
        1_000_000
    );
    assert_eq!(oc_models["claude-sonnet-5-5"]["limit"]["output"], 128_000);
    assert_eq!(oc_models["gemini-4-hydrogen"]["limit"]["context"], 512_000);
    assert_eq!(oc_models["gemini-4-hydrogen"]["limit"]["output"], 64_000);

    // Cline
    let mut cline_p = Provider::new(
        "office",
        ToolKind::Cline,
        Some("https://gw.example/v1".into()),
    );
    cline_p.extra = json!({
        "model": "claude-sonnet-5-5",
        "model_list": ["gemini-4-hydrogen"]
    });
    core.add_provider(cline_p, Some("sk-test")).unwrap();
    core.use_provider(ToolKind::Cline, "office", true).unwrap();
    let cline_settings_raw =
        std::fs::read_to_string(dir.path().join("home/.cline/data/settings/providers.json"))
            .unwrap();
    let cline_settings: serde_json::Value = serde_json::from_str(&cline_settings_raw).unwrap();
    assert_eq!(
        cline_settings["providers"]["openai-compatible"]["settings"]["contextWindow"],
        1_000_000
    );
    assert_eq!(
        cline_settings["providers"]["openai-compatible"]["settings"]["maxTokens"],
        128_000
    );
    let cline_models_raw =
        std::fs::read_to_string(dir.path().join("home/.cline/data/settings/models.json")).unwrap();
    let cline_models: serde_json::Value = serde_json::from_str(&cline_models_raw).unwrap();
    assert_eq!(
        cline_models["providers"]["openai-compatible"]["models"]["gemini-4-hydrogen"]
            ["contextWindow"],
        512_000
    );
    assert_eq!(
        cline_models["providers"]["openai-compatible"]["models"]["gemini-4-hydrogen"]["maxTokens"],
        64_000
    );

    // Codex
    let mut codex_p = Provider::new(
        "office",
        ToolKind::Codex,
        Some("https://gw.example/v1".into()),
    );
    codex_p.extra = json!({ "model": "claude-sonnet-5-5" });
    core.add_provider(codex_p, Some("sk-test")).unwrap();
    core.use_provider(ToolKind::Codex, "office", true).unwrap();
    let codex_raw = std::fs::read_to_string(dir.path().join("home/.codex/config.toml")).unwrap();
    let codex_cfg: toml::Value = toml::from_str(&codex_raw).unwrap();
    assert_eq!(
        codex_cfg["model_context_window"].as_integer(),
        Some(1_000_000)
    );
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
fn parse_models_catalog_response_extracts_context_and_output_limits() {
    use crate::store::db::ModelCatalogEntry;

    let body = br#"{"object":"list","data":[
        {"id":"claude-sonnet-5-5","max_input_tokens":1000000,"max_output_tokens":128000},
        {"id":"local","context_length":224000,"top_provider":{"max_completion_tokens":32000}},
        {"id":"plain"},
        {"id":"zero","max_input_tokens":0,"max_output_tokens":null}
    ]}"#;
    assert_eq!(
        parse_models_catalog_response(body).unwrap(),
        vec![
            ModelCatalogEntry {
                id: "claude-sonnet-5-5".into(),
                context_window: Some(1_000_000),
                max_output_tokens: Some(128_000),
                capabilities: None,
            },
            ModelCatalogEntry {
                id: "local".into(),
                context_window: Some(224_000),
                max_output_tokens: Some(32_000),
                capabilities: None,
            },
            ModelCatalogEntry {
                id: "plain".into(),
                context_window: None,
                max_output_tokens: None,
                capabilities: None,
            },
            ModelCatalogEntry {
                id: "zero".into(),
                context_window: None,
                max_output_tokens: None,
                capabilities: None,
            },
        ]
    );
}

#[test]
fn provider_catalog_entries_persist_context_and_max_output_tokens() {
    use crate::store::db::ModelCatalogEntry;

    let (_dir, core) = setup();
    let p = Provider::new("office", ToolKind::Pi, Some("https://gw.example/v1".into()));
    let n = core
        .db()
        .upsert_provider_catalog_entries(
            &p,
            &[
                ModelCatalogEntry {
                    id: "claude-sonnet-5-5".into(),
                    context_window: Some(1_000_000),
                    max_output_tokens: Some(128_000),
                    capabilities: None,
                },
                ModelCatalogEntry {
                    id: "plain".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: None,
                },
            ],
        )
        .unwrap();
    assert_eq!(n, 2);
    let rows = core.db().list_provider_catalog(Some("office")).unwrap();
    assert_eq!(rows.len(), 2);
    let claude = rows
        .iter()
        .find(|r| r.model_id == "claude-sonnet-5-5")
        .unwrap();
    assert_eq!(claude.context_window, Some(1_000_000));
    assert_eq!(claude.max_output_tokens, Some(128_000));
    let plain = rows.iter().find(|r| r.model_id == "plain").unwrap();
    assert_eq!(plain.context_window, None);
    assert_eq!(plain.max_output_tokens, None);
}

#[test]
fn parse_models_catalog_response_extracts_reasoning_capabilities() {
    use crate::model_capability::{ReasoningBudget, ReasoningCapability};

    let body = br#"{"data":[
        {
            "id": "claude-adaptive-only",
            "max_output_tokens": 64000,
            "capabilities": {
                "thinking": {
                    "supported": true,
                    "types": {
                        "adaptive": {"supported": true},
                        "enabled": {"supported": false},
                        "disabled": {"supported": false}
                    }
                },
                "effort": {
                    "low": {"supported": true},
                    "medium": {"supported": false},
                    "high": {"supported": true},
                    "xhigh": {"supported": true},
                    "max": {"supported": true}
                }
            }
        },
        {
            "id": "claude-multi-type",
            "capabilities": {
                "thinking": {
                    "supported": true,
                    "types": {
                        "adaptive": {"supported": true},
                        "enabled": {"supported": true},
                        "disabled": {"supported": true}
                    }
                }
            }
        },
        {
            "id": "openrouter-all-efforts",
            "reasoning": {"supported_efforts": null, "mandatory": false, "default_effort": "medium"}
        },
        {
            "id": "openrouter-params-only",
            "supported_parameters": ["temperature", "reasoning_effort"]
        },
        {
            "id": "models-dev-shape",
            "max_output_tokens": 16000,
            "reasoning": true,
            "reasoning_options": [
                {"type": "toggle"},
                {"type": "effort", "values": ["high", "bogus", "low", "low"]},
                {"type": "budget_tokens", "min": 1024, "max": 32000}
            ]
        },
        {"id": "plain-unknown"}
    ]}"#;

    let parsed = parse_models_catalog_response(body).unwrap();
    let by_id = |id: &str| parsed.iter().find(|m| m.id == id).unwrap();

    assert_eq!(
        by_id("claude-adaptive-only").capabilities,
        Some(ReasoningCapability {
            supported: Some(true),
            toggle: Some(false),
            efforts: Some(vec![
                "low".into(),
                "high".into(),
                "xhigh".into(),
                "max".into()
            ]),
            mandatory: Some(true),
            thinking_types: Some(vec!["adaptive".into()]),
            adaptive_only: Some(true),
            ..Default::default()
        })
    );

    let multi = by_id("claude-multi-type").capabilities.as_ref().unwrap();
    assert_eq!(multi.toggle, Some(true));
    assert_eq!(multi.adaptive_only, None);
    assert!(!multi.is_adaptive_only());

    let or_all = by_id("openrouter-all-efforts")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(or_all.supported, Some(true));
    assert_eq!(or_all.efforts, None);
    assert_eq!(or_all.mandatory, Some(false));
    assert_eq!(or_all.default_effort.as_deref(), Some("medium"));

    let or_params = by_id("openrouter-params-only")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(or_params.supported, Some(true));
    assert_eq!(or_params.efforts, None);

    assert_eq!(
        by_id("models-dev-shape").capabilities,
        Some(ReasoningCapability {
            supported: Some(true),
            toggle: Some(true),
            efforts: Some(vec!["low".into(), "high".into()]),
            budget: Some(ReasoningBudget {
                min: Some(1024),
                max: None
            }),
            ..Default::default()
        })
    );

    assert_eq!(by_id("plain-unknown").capabilities, None);
}

#[test]
fn pi_enrich_and_gateway_apply_preserve_origin_compat_and_user_overrides() {
    use crate::adapters::adapter_for;
    use crate::model_capability::ReasoningCapability;
    use crate::store::db::ModelCatalogEntry;

    let (dir, core) = setup();
    let adapter = adapter_for(ToolKind::Pi, &dir.path().join("home"));

    // 1. Known Chat host (DeepSeek) with NO catalog rows still gets minimal compat on loopback.
    let mut ds = Provider::new(
        "ds",
        ToolKind::Pi,
        Some("https://api.deepseek.com/v1".into()),
    );
    ds.extra = json!({"model": "deepseek-reasoner"});
    core.add_provider(ds.clone(), Some("k")).unwrap();
    let ds_enriched = core.enrich_model_metadata(ds.clone()).unwrap();
    assert_eq!(ds_enriched.extra["compat"]["thinkingFormat"], "deepseek");
    assert_eq!(ds_enriched.extra["compat"]["supportsStore"], false);
    assert_eq!(ds_enriched.extra["compat"]["maxTokensField"], "max_tokens");
    assert_eq!(
        ds_enriched.extra["compat"]["requiresReasoningContentOnAssistantMessages"],
        true
    );
    // enrich must not persist back to DB.
    let stored_ds = core
        .list(Some(ToolKind::Pi))
        .unwrap()
        .into_iter()
        .find(|p| p.id == "ds")
        .unwrap();
    assert!(stored_ds.extra.get("compat").is_none());

    adapter.apply_gateway(&ds_enriched, "tok", 24860).unwrap();
    let models_json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("home/.pi/agent/models.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        models_json["providers"]["xfade"]["baseUrl"],
        "http://127.0.0.1:24860/v1"
    );
    assert_eq!(
        models_json["providers"]["xfade"]["compat"]["thinkingFormat"],
        "deepseek"
    );

    // 2. Switching to unknown host with no confirmed reasoning removes old compat.
    let mut plain = Provider::new(
        "plain",
        ToolKind::Pi,
        Some("https://relay.example/v1".into()),
    );
    plain.extra = json!({"model": "m1"});
    let plain_enriched = core.enrich_model_metadata(plain).unwrap();
    assert!(plain_enriched.extra.get("compat").is_none());
    adapter
        .apply_gateway(&plain_enriched, "tok", 24860)
        .unwrap();
    let models_json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("home/.pi/agent/models.json")).unwrap(),
    )
    .unwrap();
    assert!(models_json["providers"]["xfade"].get("compat").is_none());

    // 3. Unknown host with explicit user thinkingFormat keeps user choice without openai effort injection.
    let mut relay = Provider::new(
        "relay",
        ToolKind::Pi,
        Some("https://relay.example/v1".into()),
    );
    relay.extra = json!({
        "model": "r1",
        "compat": {"thinkingFormat": "qwen"}
    });
    core.db()
        .upsert_provider_catalog_entries(
            &relay,
            &[ModelCatalogEntry {
                id: "r1".into(),
                context_window: None,
                max_output_tokens: None,
                capabilities: Some(ReasoningCapability {
                    supported: Some(true),
                    efforts: Some(vec!["low".into(), "high".into(), "max".into()]),
                    ..Default::default()
                }),
            }],
        )
        .unwrap();
    let relay_enriched = core.enrich_model_metadata(relay).unwrap();
    assert_eq!(
        relay_enriched.extra["compat"],
        json!({"thinkingFormat": "qwen"})
    );
    assert_eq!(relay_enriched.extra["models"][0]["reasoning"], true);
    assert_eq!(
        relay_enriched.extra["models"][0]["thinkingLevelMap"]["max"],
        "max"
    );
    assert!(relay_enriched.extra["models"][0]["thinkingLevelMap"]["medium"].is_null());

    // 4. Adaptive-only Messages model sets forceAdaptiveThinking; user reasoning:false blocks it.
    let mut ant = Provider::new(
        "ant",
        ToolKind::Pi,
        Some("https://api.anthropic.com".into()),
    );
    ant.protocol = ProviderProtocol::Messages;
    ant.extra = json!({
        "model": "claude-x",
        "model_list": ["claude-off"],
        "models": [{"id": "claude-off", "reasoning": false}]
    });
    let adaptive_cap = ReasoningCapability {
        supported: Some(true),
        mandatory: Some(true),
        thinking_types: Some(vec!["adaptive".into()]),
        adaptive_only: Some(true),
        ..Default::default()
    };
    core.db()
        .upsert_provider_catalog_entries(
            &ant,
            &[
                ModelCatalogEntry {
                    id: "claude-x".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(adaptive_cap.clone()),
                },
                ModelCatalogEntry {
                    id: "claude-off".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(adaptive_cap),
                },
            ],
        )
        .unwrap();
    let ant_enriched = core.enrich_model_metadata(ant).unwrap();
    assert!(ant_enriched.extra.get("compat").is_none());
    let models = ant_enriched.extra["models"].as_array().unwrap();
    let cx = models.iter().find(|m| m["id"] == "claude-x").unwrap();
    assert_eq!(cx["reasoning"], true);
    assert!(cx["thinkingLevelMap"]["off"].is_null());
    assert_eq!(cx["compat"]["forceAdaptiveThinking"], true);
    let coff = models.iter().find(|m| m["id"] == "claude-off").unwrap();
    assert_eq!(coff["reasoning"], false);
    assert!(coff.get("thinkingLevelMap").is_none());
    assert!(coff.get("compat").is_none());

    // 5. Provider-level user forceAdaptiveThinking: false blocks auto model-level true,
    //    while explicit model-level true still wins over provider-level false.
    let mut ant_no_adaptive = Provider::new(
        "ant-no-adaptive",
        ToolKind::Pi,
        Some("https://api.anthropic.com".into()),
    );
    ant_no_adaptive.protocol = ProviderProtocol::Messages;
    ant_no_adaptive.extra = json!({
        "model": "claude-x",
        "model_list": ["claude-force"],
        "compat": {"forceAdaptiveThinking": false},
        "models": [
            {"id": "claude-force", "compat": {"forceAdaptiveThinking": true}}
        ]
    });
    let adaptive_cap_provider_override = ReasoningCapability {
        supported: Some(true),
        mandatory: Some(true),
        thinking_types: Some(vec!["adaptive".into()]),
        adaptive_only: Some(true),
        ..Default::default()
    };
    core.db()
        .upsert_provider_catalog_entries(
            &ant_no_adaptive,
            &[
                ModelCatalogEntry {
                    id: "claude-x".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(adaptive_cap_provider_override.clone()),
                },
                ModelCatalogEntry {
                    id: "claude-force".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(adaptive_cap_provider_override),
                },
            ],
        )
        .unwrap();
    let ant_no_adaptive_enriched = core.enrich_model_metadata(ant_no_adaptive).unwrap();
    assert_eq!(
        ant_no_adaptive_enriched.extra["compat"]["forceAdaptiveThinking"],
        false
    );
    let override_models = ant_no_adaptive_enriched.extra["models"].as_array().unwrap();
    let cx_no_adaptive = override_models
        .iter()
        .find(|m| m["id"] == "claude-x")
        .unwrap();
    assert!(cx_no_adaptive.get("compat").is_none());
    let c_force = override_models
        .iter()
        .find(|m| m["id"] == "claude-force")
        .unwrap();
    assert_eq!(c_force["compat"]["forceAdaptiveThinking"], true);

    // 6. A -> DeepSeek switch strips stale model-level requiresReasoningContentOnAssistantMessages: false
    //    so DeepSeek's provider-level true is not shadowed during multi-turn tool replay.
    let mut prev = Provider::new(
        "prev",
        ToolKind::Pi,
        Some("https://relay.example/v1".into()),
    );
    prev.extra = json!({
        "model": "shared-ds",
        "models": [{
            "id": "shared-ds",
            "compat": {
                "requiresReasoningContentOnAssistantMessages": false,
                "supportsStrictMode": true
            }
        }]
    });
    adapter.apply_gateway(&prev, "tok", 24860).unwrap();
    let mut ds_switch = Provider::new(
        "ds2",
        ToolKind::Pi,
        Some("https://api.deepseek.com/v1".into()),
    );
    ds_switch.extra = json!({"model": "shared-ds"});
    let ds_switch_enriched = core.enrich_model_metadata(ds_switch).unwrap();
    adapter
        .apply_gateway(&ds_switch_enriched, "tok", 24860)
        .unwrap();
    let models_json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("home/.pi/agent/models.json")).unwrap(),
    )
    .unwrap();
    let xfade_prov = &models_json["providers"]["xfade"];
    assert_eq!(
        xfade_prov["compat"]["requiresReasoningContentOnAssistantMessages"],
        true
    );
    let shared_model = xfade_prov["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "shared-ds")
        .unwrap();
    assert_eq!(shared_model["compat"], json!({"supportsStrictMode": true}));
}

#[test]
fn opencode_enrich_projects_capabilities_and_respects_user_overrides() {
    use crate::model_capability::{ReasoningBudget, ReasoningCapability};
    use crate::store::db::ModelCatalogEntry;

    let (_dir, core) = setup();
    let mut oc = Provider::new(
        "oc",
        ToolKind::OpenCode,
        Some("https://gw.example/v1".into()),
    );
    oc.extra = json!({
        "model": "m-auto",
        "model_list": ["m-off", "m-custom", "m-empty-efforts", "m-plain"],
        "models": {
            "m-off": {"name": "m-off", "reasoning": false},
            "m-custom": {"name": "Custom", "reasoning_options": [{"type": "toggle"}]}
        }
    });
    let cap = ReasoningCapability {
        supported: Some(true),
        toggle: Some(true),
        efforts: Some(vec!["low".into(), "high".into()]),
        budget: Some(ReasoningBudget {
            min: Some(1024),
            max: Some(8192),
        }),
        ..Default::default()
    };
    core.db()
        .upsert_provider_catalog_entries(
            &oc,
            &[
                ModelCatalogEntry {
                    id: "m-auto".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(cap.clone()),
                },
                ModelCatalogEntry {
                    id: "m-off".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(cap.clone()),
                },
                ModelCatalogEntry {
                    id: "m-custom".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(cap),
                },
                ModelCatalogEntry {
                    id: "m-empty-efforts".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: Some(ReasoningCapability {
                        supported: Some(true),
                        efforts: Some(vec![]),
                        ..Default::default()
                    }),
                },
                ModelCatalogEntry {
                    id: "m-plain".into(),
                    context_window: None,
                    max_output_tokens: None,
                    capabilities: None,
                },
            ],
        )
        .unwrap();

    let enriched = core.enrich_model_metadata(oc).unwrap();
    let models = enriched.extra["models"].as_object().unwrap();
    assert_eq!(models["m-auto"]["reasoning"], true);
    assert!(models["m-auto"].get("limit").is_none());
    assert_eq!(
        models["m-auto"]["reasoning_options"],
        json!([
            {"type": "toggle"},
            {"type": "effort", "values": ["low", "high"]},
            {"type": "budget_tokens", "min": 1024, "max": 8192}
        ])
    );
    assert_eq!(models["m-off"]["reasoning"], false);
    assert!(models["m-off"].get("reasoning_options").is_none());
    assert_eq!(
        models["m-custom"]["reasoning_options"],
        json!([{"type": "toggle"}])
    );
    assert_eq!(models["m-empty-efforts"]["reasoning"], true);
    assert_eq!(
        models["m-empty-efforts"]["reasoning_options"],
        json!([{"type": "effort", "values": []}])
    );
    assert!(models.get("m-plain").is_none());
}

#[test]
fn pi_omp_openclaw_read_current_apply_roundtrip_preserves_compat_and_models() {
    use crate::adapters::adapter_for;

    for tool in [ToolKind::Pi, ToolKind::OhMyPi, ToolKind::OpenClaw] {
        let dir = tempfile::tempdir().unwrap();
        let adapter = adapter_for(tool, dir.path());
        let mut p = Provider::new("orig", tool, Some("https://api.deepseek.com/v1".into()));
        p.extra = json!({
            "model": "m1",
            "compat": {"thinkingFormat": "deepseek", "supportsStore": false},
            "models": [
                {
                    "id": "m1",
                    "name": "Model One",
                    "reasoning": true,
                    "thinkingLevelMap": {"off": null, "max": "max"},
                    "compat": {"forceAdaptiveThinking": false, "supportsStrictMode": true}
                }
            ]
        });
        adapter.apply(&p, Some("sk-1")).unwrap();
        let (imported, key) = adapter.read_current().unwrap().unwrap();
        if tool == ToolKind::OpenClaw {
            // OpenClaw 2026.11.8 rejects provider-level `compat` and model-level
            // `compat.forceAdaptiveThinking` via `additionalProperties: false`.
            assert!(imported.extra.get("compat").is_none(), "{tool}");
            assert_eq!(imported.extra["models"][0]["reasoning"], true, "{tool}");
            assert_eq!(
                imported.extra["models"][0]["thinkingLevelMap"]["off"],
                serde_json::Value::Null,
                "{tool}"
            );
            assert_eq!(
                imported.extra["models"][0]["compat"],
                json!({"supportsStrictMode": true}),
                "{tool}"
            );
        } else {
            assert_eq!(imported.extra["compat"], p.extra["compat"], "{tool}");
            assert_eq!(imported.extra["models"][0]["reasoning"], true, "{tool}");
            assert_eq!(
                imported.extra["models"][0]["thinkingLevelMap"]["off"],
                serde_json::Value::Null,
                "{tool}"
            );
            assert_eq!(
                imported.extra["models"][0]["compat"]["forceAdaptiveThinking"], false,
                "{tool}"
            );
        }
        adapter.apply(&imported, key.as_deref()).unwrap();
        let (roundtripped, _) = adapter.read_current().unwrap().unwrap();
        if tool == ToolKind::OpenClaw {
            assert!(roundtripped.extra.get("compat").is_none(), "{tool}");
            assert_eq!(
                roundtripped.extra["models"][0]["compat"],
                json!({"supportsStrictMode": true}),
                "{tool}"
            );
        } else {
            assert_eq!(roundtripped.extra["compat"], p.extra["compat"], "{tool}");
            assert_eq!(
                roundtripped.extra["models"][0]["compat"], p.extra["models"][0]["compat"],
                "{tool}"
            );
        }
    }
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
fn unique_probe_targets_dedups_by_tool_id_url_and_protocol() {
    let mut p1 = Provider::new("devops", ToolKind::ClaudeCode, Some("https://gw/a".into()));
    p1.protocol = ProviderProtocol::Messages;
    let mut p2 = Provider::new("devops", ToolKind::Codex, Some("https://gw/a".into()));
    p2.protocol = ProviderProtocol::Messages;
    let mut p3 = Provider::new("devops", ToolKind::Codex, Some("https://gw/v1".into()));
    p3.protocol = ProviderProtocol::Responses; // different url + protocol
    let p4 = Provider::new("office", ToolKind::OpenCode, Some("https://gw/a".into()));

    let list = vec![p1, p2.clone(), p2, p3, p4];
    let targets = Core::unique_probe_targets(&list);
    assert_eq!(targets.len(), 4);
    assert_eq!(targets[0].tool, ToolKind::ClaudeCode);
    assert_eq!(targets[1].tool, ToolKind::Codex);
    assert_eq!(targets[2].protocol, ProviderProtocol::Responses);
    assert_eq!(targets[3].id, "office");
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
