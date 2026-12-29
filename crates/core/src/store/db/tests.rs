use super::*;
use crate::models::{Provider, ProviderProtocol, ToolKind};

#[test]
fn provider_catalog_isolates_metadata_by_tool_endpoint_and_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.db")).unwrap();
    let p = Provider::new("office", ToolKind::Pi, Some("https://a.example/v1".into()));
    let mut other_tool = p.clone();
    other_tool.tool = ToolKind::Codex;
    let mut other_endpoint = p.clone();
    other_endpoint.base_url = Some("https://b.example/v1".into());
    let mut other_protocol = p.clone();
    other_protocol.protocol = ProviderProtocol::Messages;
    let mut other_id = p.clone();
    other_id.id = "other".into();
    let providers = [
        p.clone(),
        other_tool,
        other_endpoint,
        other_protocol,
        other_id,
    ];
    for (index, provider) in providers.iter().enumerate() {
        let limit = 100_000 + index as u32;
        db.upsert_provider_catalog_entries(
            provider,
            &[ModelCatalogEntry {
                id: "shared".into(),
                context_window: Some(limit),
                max_output_tokens: Some(32_000 + index as u32),
                capabilities: Some(crate::model_capability::ReasoningCapability {
                    supported: Some(index % 2 == 0),
                    ..Default::default()
                }),
            }],
        )
        .unwrap();
    }
    for (index, provider) in providers.iter().enumerate() {
        let rows = db.list_provider_model_catalog(provider).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].context_window, Some(100_000 + index as u32));
        assert_eq!(rows[0].max_output_tokens, Some(32_000 + index as u32));
        assert_eq!(
            rows[0].capabilities.as_ref().and_then(|c| c.supported),
            Some(index % 2 == 0)
        );
    }
    let mut trailing_slash = p.clone();
    trailing_slash.base_url = Some("https://a.example/v1/".into());
    assert_eq!(
        db.list_provider_model_catalog(&p).unwrap(),
        db.list_provider_model_catalog(&trailing_slash).unwrap()
    );
    let aggregate = db.list_provider_catalog(Some("office")).unwrap();
    assert_eq!(aggregate.len(), 1);
    assert_eq!(aggregate[0].context_window, None);
    assert_eq!(aggregate[0].max_output_tokens, None);
    assert_eq!(aggregate[0].capabilities, None);
    db.upsert_provider_catalog_batch("office", &["id-only".into()])
        .unwrap();
    assert_eq!(db.list_provider_model_catalog(&p).unwrap()[0].id, "shared");
    db.upsert_provider_catalog_entries(&p, &[]).unwrap();
    assert!(db.list_provider_model_catalog(&p).unwrap().is_empty());
    for provider in &providers[1..] {
        assert_eq!(db.list_provider_model_catalog(provider).unwrap().len(), 1);
    }
}

#[test]
fn provider_catalog_capabilities_aggregate_requires_all_rows_to_match_including_null() {
    use crate::model_capability::ReasoningCapability;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.db")).unwrap();
    let p1 = Provider::new("agg", ToolKind::Pi, Some("https://a.example/v1".into()));
    let p2 = Provider::new(
        "agg",
        ToolKind::OpenCode,
        Some("https://a.example/v1".into()),
    );

    let cap_a = ReasoningCapability {
        supported: Some(true),
        efforts: Some(vec!["max".into(), "low".into()]),
        ..Default::default()
    };
    let cap_b = ReasoningCapability {
        supported: Some(true),
        efforts: Some(vec!["low".into(), "max".into()]),
        ..Default::default()
    };

    // One non-NULL and one NULL must aggregate to None (SQLite COUNT(DISTINCT) ignores NULLs).
    db.upsert_provider_catalog_entries(
        &p1,
        &[ModelCatalogEntry {
            id: "m".into(),
            context_window: None,
            max_output_tokens: None,
            capabilities: Some(cap_a.clone()),
        }],
    )
    .unwrap();
    db.upsert_provider_catalog_entries(
        &p2,
        &[ModelCatalogEntry {
            id: "m".into(),
            context_window: None,
            max_output_tokens: None,
            capabilities: None,
        }],
    )
    .unwrap();
    assert_eq!(
        db.list_provider_catalog(Some("agg")).unwrap()[0].capabilities,
        None
    );

    // Semantically identical capabilities with different input effort order agree.
    db.upsert_provider_catalog_entries(
        &p2,
        &[ModelCatalogEntry {
            id: "m".into(),
            context_window: None,
            max_output_tokens: None,
            capabilities: Some(cap_b),
        }],
    )
    .unwrap();
    assert_eq!(
        db.list_provider_catalog(Some("agg")).unwrap()[0].capabilities,
        cap_a.to_catalog_json()
    );

    // Legacy non-JSON text returns None in list_provider_model_catalog without error.
    db.conn()
        .execute(
            "UPDATE provider_catalog SET capabilities = 'kept' WHERE tool = ?1 AND provider_id = 'agg'",
            params![p1.tool.as_str()],
        )
        .unwrap();
    assert_eq!(
        db.list_provider_model_catalog(&p1).unwrap()[0].capabilities,
        None
    );
}

#[test]
fn provider_catalog_migration_preserves_rows_without_trusting_legacy_limits() {
    for with_output in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let conn = Connection::open(&path).unwrap();
        let output_column = if with_output {
            "max_output_tokens INTEGER,"
        } else {
            ""
        };
        conn.execute_batch(&format!(
            "CREATE TABLE provider_catalog (
                provider_id TEXT NOT NULL, model_id TEXT NOT NULL, context_window INTEGER,
                {output_column} capabilities TEXT, fetched_at INTEGER NOT NULL,
                PRIMARY KEY(provider_id, model_id)
            );
            INSERT INTO provider_catalog (provider_id, model_id, context_window, capabilities, fetched_at)
            VALUES ('office', 'shared', 1000000, 'kept', 123);"
        )).unwrap();
        drop(conn);
        let p = Provider::new("office", ToolKind::Pi, Some("https://a.example/v1".into()));
        for _ in 0..2 {
            let db = Database::open(&path).unwrap();
            let rows = db.list_provider_catalog(Some("office")).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].context_window, Some(1_000_000));
            assert_eq!(rows[0].max_output_tokens, None);
            assert_eq!(rows[0].capabilities.as_deref(), Some("kept"));
            assert_eq!(rows[0].fetched_at, 123);
            assert!(db.list_provider_model_catalog(&p).unwrap().is_empty());
        }
    }
}

#[test]
fn test_migration_and_backfill_provider_protocol() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("test.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    // Simulate v0.12 schema without protocol column
    conn.execute(
        "CREATE TABLE providers (
                tool TEXT NOT NULL,
                id TEXT NOT NULL,
                base_url TEXT,
                key_ref TEXT NOT NULL,
                extra TEXT NOT NULL DEFAULT 'null',
                is_active INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (tool, id)
            )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO providers (tool, id, base_url, key_ref, extra, is_active)
             VALUES ('claude', 'official', NULL, 'ref1', '{}', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO providers (tool, id, base_url, key_ref, extra, is_active)
             VALUES ('claude', 'thirdparty', 'https://api.deepseek.com', 'ref2', '{}', 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO providers (tool, id, base_url, key_ref, extra, is_active)
             VALUES ('claude', 'anthropic_proxy', 'https://api.anthropic.com/v1', 'ref3', '{}', 0)",
        [],
    )
    .unwrap();
    drop(conn);

    let db = Database::open(&db_path).unwrap();
    let p_off = db.get(ToolKind::ClaudeCode, "official").unwrap().unwrap();
    assert_eq!(p_off.protocol, ProviderProtocol::Messages);

    let p_tp = db.get(ToolKind::ClaudeCode, "thirdparty").unwrap().unwrap();
    assert_eq!(p_tp.protocol, ProviderProtocol::Chat);

    let p_ap = db
        .get(ToolKind::ClaudeCode, "anthropic_proxy")
        .unwrap()
        .unwrap();
    assert_eq!(p_ap.protocol, ProviderProtocol::Messages);
}

fn sample(id: &str, tool: ToolKind) -> Provider {
    Provider::new(id, tool, Some("https://api.example.com".into()))
}

#[test]
fn crud_roundtrip() {
    let db = Database::open_memory().unwrap();
    let p = sample("kimi", ToolKind::Codex);
    db.upsert(&p).unwrap();
    let got = db.get(ToolKind::Codex, "kimi").unwrap().unwrap();
    assert_eq!(got.base_url, p.base_url);
    assert_eq!(got.key_ref, p.key_ref);
    assert!(db.get(ToolKind::ClaudeCode, "kimi").unwrap().is_none());
}

#[test]
fn smart_enabled_defaults_off_and_roundtrips() {
    let db = Database::open_memory().unwrap();
    assert!(!db.smart_enabled().unwrap());
    db.set_smart_enabled(true).unwrap();
    assert!(db.smart_enabled().unwrap());
    db.set_smart_enabled(false).unwrap();
    assert!(!db.smart_enabled().unwrap());
}

#[test]
fn clear_routes_keeps_smart_enabled() {
    // `xfade proxy clear` clears the route set; it must not silently
    // reset the independent Smart Fader toggle.
    let db = Database::open_memory().unwrap();
    db.set_routes(&["p1".to_string()], None, "chat").unwrap();
    db.set_smart_enabled(true).unwrap();

    db.clear_routes().unwrap();

    assert!(db.smart_enabled().unwrap());
    // No routes left to serve.
    assert!(db.get_routes().unwrap().is_none());
}

#[test]
fn set_routes_with_models_roundtrips() {
    let db = Database::open_memory().unwrap();
    let mut models = BTreeMap::new();
    models.insert("freebuff".to_string(), "z-ai/glm-5.3-flash".to_string());
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    db.set_routes_with_models(
        &["freebuff".into(), "omni".into()],
        Some("global-fallback"),
        "chat",
        &models,
    )
    .unwrap();

    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["freebuff".to_string(), "omni".to_string()]);
    assert_eq!(model_override.as_deref(), Some("global-fallback"));
    assert_eq!(target_protocol, "chat");
    assert_eq!(db.get_route_models().unwrap(), models);
}

#[test]
fn get_route_models_defaults_to_empty_map() {
    let db = Database::open_memory().unwrap();
    assert!(db.get_route_models().unwrap().is_empty());
    // Legacy set_routes never writes the column → still empty.
    db.set_routes(&["yy".into()], None, "chat").unwrap();
    assert!(db.get_route_models().unwrap().is_empty());
}

#[test]
fn legacy_set_routes_preserves_new_columns() {
    // GUI + test callers use the three-arg set_routes. Its column-scoped
    // upsert must not wipe a CLI-configured model map or the 4xx toggle.
    let db = Database::open_memory().unwrap();
    let mut models = BTreeMap::new();
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    db.set_routes_with_models(&["omni".into()], None, "chat", &models)
        .unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();

    db.set_routes(&["omni".into(), "bak".into()], None, "chat")
        .unwrap();

    assert_eq!(db.get_route_models().unwrap(), models);
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());
    let (routes, _, _) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["omni".to_string(), "bak".to_string()]);
}

#[test]
fn set_failover_4xx_defaults_off_and_roundtrips() {
    let db = Database::open_memory().unwrap();
    assert!(!db.get_failover_4xx().unwrap());
    db.set_failover_4xx(true).unwrap();
    assert!(db.get_failover_4xx().unwrap());
    db.set_failover_4xx(false).unwrap();
    assert!(!db.get_failover_4xx().unwrap());
}

#[test]
fn failover_4xx_toggle_keeps_routes_and_models() {
    let db = Database::open_memory().unwrap();
    let mut models = BTreeMap::new();
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    db.set_routes_with_models(&["omni".into()], None, "chat", &models)
        .unwrap();

    db.set_failover_4xx(true).unwrap();

    let (routes, _, _) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["omni".to_string()]);
    assert_eq!(db.get_route_models().unwrap(), models);
    assert!(db.get_failover_4xx().unwrap());
}

#[test]
fn clear_routes_resets_models_but_keeps_toggles() {
    let db = Database::open_memory().unwrap();
    let mut models = BTreeMap::new();
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    db.set_routes_with_models(&["omni".into()], None, "chat", &models)
        .unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();

    db.clear_routes().unwrap();

    assert!(db.get_route_models().unwrap().is_empty());
    // Independent toggles survive a route clear.
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());
    assert!(db.get_routes().unwrap().is_none());
}

#[test]
fn proxy_use_does_not_reset_toggles() {
    // `xfade proxy use` goes through set_routes_with_models; it must not
    // flip the Smart Fader or the 4xx failover switch.
    let db = Database::open_memory().unwrap();
    db.set_smart_enabled(true).unwrap();
    db.set_failover_4xx(true).unwrap();

    db.set_routes_with_models(&["yy".into()], None, "chat", &BTreeMap::new())
        .unwrap();

    assert!(db.smart_enabled().unwrap());
    assert!(db.get_failover_4xx().unwrap());
}

fn sample_model_routes() -> ModelRoutes {
    let mut map = ModelRoutes::new();
    map.insert(
        "auto/best-fast".to_string(),
        ModelRoute {
            route_id: "omni".to_string(),
            upstream_model: "auto/best-fast".to_string(),
        },
    );
    map.insert(
        "omni/gpt-x".to_string(),
        ModelRoute {
            route_id: "omni".to_string(),
            upstream_model: "gpt-x".to_string(),
        },
    );
    map
}

#[test]
fn models_merge_enabled_defaults_off_and_roundtrips() {
    let db = Database::open_memory().unwrap();
    assert!(!db.models_merge_enabled().unwrap());
    db.set_models_merge_enabled(true).unwrap();
    assert!(db.models_merge_enabled().unwrap());
    db.set_models_merge_enabled(false).unwrap();
    assert!(!db.models_merge_enabled().unwrap());
}

#[test]
fn handover_auto_inject_defaults_off_and_roundtrips() {
    let db = Database::open_memory().unwrap();
    assert!(!db.handover_auto_inject_enabled().unwrap());
    db.set_handover_auto_inject_enabled(true).unwrap();
    assert!(db.handover_auto_inject_enabled().unwrap());
    db.set_handover_auto_inject_enabled(false).unwrap();
    assert!(!db.handover_auto_inject_enabled().unwrap());
}

#[test]
fn models_merge_toggle_keeps_routes_and_models() {
    let db = Database::open_memory().unwrap();
    let mut models = BTreeMap::new();
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    db.set_routes_with_models(&["omni".into()], None, "chat", &models)
        .unwrap();
    db.set_model_routes(&sample_model_routes()).unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();

    db.set_models_merge_enabled(true).unwrap();

    let (routes, _, _) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["omni".to_string()]);
    assert_eq!(db.get_route_models().unwrap(), models);
    assert_eq!(db.get_model_routes().unwrap(), sample_model_routes());
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());
    assert!(db.models_merge_enabled().unwrap());
}

#[test]
fn get_model_routes_defaults_to_empty_map() {
    let db = Database::open_memory().unwrap();
    assert!(db.get_model_routes().unwrap().is_empty());
    db.set_routes(&["yy".into()], None, "chat").unwrap();
    assert!(db.get_model_routes().unwrap().is_empty());
}

#[test]
fn set_model_routes_roundtrips_and_preserves_toggles() {
    let db = Database::open_memory().unwrap();
    db.set_routes_with_models(&["omni".into()], None, "chat", &BTreeMap::new())
        .unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();
    db.set_models_merge_enabled(true).unwrap();

    let map = sample_model_routes();
    db.set_model_routes(&map).unwrap();

    assert_eq!(db.get_model_routes().unwrap(), map);
    let (routes, _, _) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["omni".to_string()]);
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());
    assert!(db.models_merge_enabled().unwrap());
}

#[test]
fn clear_routes_clears_model_routes_map_but_keeps_toggles() {
    let db = Database::open_memory().unwrap();
    db.set_routes_with_models(&["omni".into()], None, "chat", &BTreeMap::new())
        .unwrap();
    db.set_model_routes(&sample_model_routes()).unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();
    db.set_models_merge_enabled(true).unwrap();

    db.clear_routes().unwrap();

    assert!(db.get_model_routes().unwrap().is_empty());
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());
    assert!(db.models_merge_enabled().unwrap());
    assert!(db.get_routes().unwrap().is_none());
}

#[test]
fn proxy_use_clears_stale_model_routes_map() {
    let db = Database::open_memory().unwrap();
    db.set_model_routes(&sample_model_routes()).unwrap();
    db.set_models_merge_enabled(true).unwrap();

    db.set_routes_with_models(&["yy".into()], None, "chat", &BTreeMap::new())
        .unwrap();

    assert!(db.get_model_routes().unwrap().is_empty());
    assert!(db.models_merge_enabled().unwrap());
}

#[test]
fn legacy_set_routes_clears_model_routes_map() {
    let db = Database::open_memory().unwrap();
    db.set_model_routes(&sample_model_routes()).unwrap();
    db.set_models_merge_enabled(true).unwrap();
    db.set_failover_4xx(true).unwrap();

    db.set_routes(&["yy".into()], None, "chat").unwrap();

    assert!(db.get_model_routes().unwrap().is_empty());
    assert!(db.models_merge_enabled().unwrap());
    assert!(db.get_failover_4xx().unwrap());
}

#[test]
fn set_tool_routes_clears_stale_model_routes_map_and_preserves_proxy_state() {
    let db = Database::open_memory().unwrap();
    db.set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    db.set_model_routes(&sample_model_routes()).unwrap();
    db.set_models_merge_enabled(true).unwrap();
    db.set_failover_4xx(true).unwrap();
    db.set_smart_enabled(true).unwrap();

    db.set_tool_routes("pi", &["p2".into(), "p1".into()], None, "chat")
        .unwrap();

    assert!(db.get_model_routes().unwrap().is_empty());
    assert_eq!(
        db.get_routes().unwrap().unwrap().0,
        vec!["p1".to_string(), "p2".to_string()]
    );
    assert!(db.models_merge_enabled().unwrap());
    assert!(db.get_failover_4xx().unwrap());
    assert!(db.smart_enabled().unwrap());

    // Safe when proxy_state row does not exist yet.
    let fresh = Database::open_memory().unwrap();
    fresh
        .set_tool_routes("pi", &["p2".into()], None, "chat")
        .unwrap();
    assert!(fresh.get_model_routes().unwrap().is_empty());
    assert!(fresh.get_routes().unwrap().is_none());
}

#[test]
fn repo_maps_upsert_and_get() {
    let db = Database::open_memory().unwrap();
    assert!(db.get_repo_map("/proj").unwrap().is_none());

    db.save_repo_map("/proj", "fp1", r#"{"lang":"rust"}"#)
        .unwrap();
    let (fp, map) = db.get_repo_map("/proj").unwrap().unwrap();
    assert_eq!(fp, "fp1");
    assert_eq!(map, r#"{"lang":"rust"}"#);

    // Same root overwrites (cache semantics).
    db.save_repo_map("/proj", "fp2", r#"{"lang":"go"}"#)
        .unwrap();
    let (fp, _) = db.get_repo_map("/proj").unwrap().unwrap();
    assert_eq!(fp, "fp2");

    // Distinct roots coexist.
    db.save_repo_map("/other", "fp3", "{}").unwrap();
    assert!(db.get_repo_map("/other").unwrap().is_some());
}

#[test]
fn latest_repo_map_returns_most_recently_written() {
    let db = Database::open_memory().unwrap();
    assert!(db.latest_repo_map().unwrap().is_none());
    db.save_repo_map("/a", "fp1", r#"{"lang":"rust"}"#).unwrap();
    db.save_repo_map("/b", "fp2", r#"{"lang":"go"}"#).unwrap();
    let (root, _) = db.latest_repo_map().unwrap().unwrap();
    assert_eq!(root, "/b");
    // Re-saving /a makes it the latest again (rowid ordering, immune to
    // same-second timestamp ties).
    db.save_repo_map("/a", "fp3", r#"{"lang":"rust"}"#).unwrap();
    let (root, map) = db.latest_repo_map().unwrap().unwrap();
    assert_eq!(root, "/a");
    assert_eq!(map, r#"{"lang":"rust"}"#);
}

#[test]
fn test_model_mappings_crud_and_preservation() {
    let db = Database::open_memory().unwrap();
    assert!(db.get_model_mappings().unwrap().is_empty());
    assert!(db
        .get_mappings_for_client_model("sonnet")
        .unwrap()
        .is_empty());

    // Single set
    db.set_model_mapping("sonnet", "anthropic", "claude-3-7-sonnet-20250219")
        .unwrap();
    let map = db.get_mappings_for_client_model("sonnet").unwrap();
    assert_eq!(map.len(), 1);
    assert_eq!(map.get("anthropic").unwrap(), "claude-3-7-sonnet-20250219");

    // Additive batch set
    db.set_model_mappings_batch(
        "sonnet",
        &[
            ("deepseek".into(), "deepseek-chat".into()),
            ("*".into(), "claude-3-7-sonnet".into()),
        ],
    )
    .unwrap();
    let map2 = db.get_mappings_for_client_model("sonnet").unwrap();
    assert_eq!(map2.len(), 3);
    assert_eq!(map2.get("anthropic").unwrap(), "claude-3-7-sonnet-20250219");
    assert_eq!(map2.get("deepseek").unwrap(), "deepseek-chat");
    assert_eq!(map2.get("*").unwrap(), "claude-3-7-sonnet");

    // Verify whitespace trimming on lookup
    let map_trimmed = db.get_mappings_for_client_model("  sonnet  ").unwrap();
    assert_eq!(map_trimmed.len(), 3);

    // Verify full dictionary
    let all = db.get_model_mappings().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all.get("sonnet").unwrap().len(), 3);

    // Verify clear_routes does not erase model_mappings
    db.clear_routes().unwrap();
    assert_eq!(db.get_mappings_for_client_model("sonnet").unwrap().len(), 3);

    // Remove single provider mapping
    assert!(db.remove_model_mapping("sonnet", Some("deepseek")).unwrap());
    assert_eq!(db.get_mappings_for_client_model("sonnet").unwrap().len(), 2);
    assert!(!db
        .remove_model_mapping("sonnet", Some("nonexistent"))
        .unwrap());

    // Remove whole alias
    assert!(db.remove_model_mapping("sonnet", None).unwrap());
    assert!(db
        .get_mappings_for_client_model("sonnet")
        .unwrap()
        .is_empty());

    // Clear all
    db.set_model_mapping("haiku", "anthropic", "claude-3-5-haiku")
        .unwrap();
    db.clear_model_mappings().unwrap();
    assert!(db.get_model_mappings().unwrap().is_empty());
}

#[test]
fn test_model_map_profiles_and_batch_apply() {
    let db = Database::open_memory().unwrap();
    let applied = db
        .apply_model_mappings_batch(
            &[
                ("sonnet".into(), "ds".into(), "deepseek-chat".into()),
                ("opus".into(), "ds".into(), "deepseek-reasoner".into()),
            ],
            true,
        )
        .unwrap();
    assert_eq!(applied, 2);
    db.save_model_map_profile("daily-ds", "DeepSeek daily", None)
        .unwrap();

    // Replace with another mapping set and save second profile
    db.apply_model_mappings_batch(&[("sonnet".into(), "glm".into(), "glm-4.5".into())], true)
        .unwrap();
    db.save_model_map_profile("glm-only", "GLM fallback", None)
        .unwrap();

    // Switch back to daily-ds with replace=true
    let switched = db.switch_model_map_profile("daily-ds", true).unwrap();
    assert_eq!(switched, 2);
    let active_maps = db.get_model_mappings().unwrap();
    assert_eq!(active_maps.len(), 2);
    assert_eq!(active_maps["sonnet"]["ds"], "deepseek-chat");

    let profiles = db.list_model_map_profiles().unwrap();
    assert_eq!(profiles.len(), 2);
    assert!(
        profiles
            .iter()
            .find(|p| p.name == "daily-ds")
            .unwrap()
            .is_active
    );
    assert!(
        !profiles
            .iter()
            .find(|p| p.name == "glm-only")
            .unwrap()
            .is_active
    );

    // Merge second profile on top of daily-ds
    db.switch_model_map_profile("glm-only", false).unwrap();
    let merged = db.get_model_mappings().unwrap();
    assert_eq!(merged["sonnet"]["ds"], "deepseek-chat");
    assert_eq!(merged["sonnet"]["glm"], "glm-4.5");

    assert!(db.delete_model_map_profile("glm-only").unwrap());
    assert!(!db.delete_model_map_profile("glm-only").unwrap());

    // Replace with empty entries must refuse and preserve existing mappings
    let err = db.apply_model_mappings_batch(&[], true).unwrap_err();
    assert!(err.to_string().contains("refusing to replace"));
    assert_eq!(db.get_model_mappings().unwrap().len(), 2);
}

#[test]
fn model_map_profile_snapshots_and_switches_full_bundle() {
    use crate::model_alias::{RouteSource, Tier};

    let db = Database::open_memory().unwrap();
    db.set_model_mapping("sonnet", "ds", "deepseek-chat")
        .unwrap();
    db.upsert_tier_route(
        "claude",
        Tier::Flagship,
        "ds",
        "deepseek-reasoner",
        Some(1),
        Some(100),
        RouteSource::Manual,
    )
    .unwrap();
    db.upsert_tier_route(
        "*",
        Tier::Balanced,
        "glm",
        "glm-5",
        None,
        None,
        RouteSource::Preset,
    )
    .unwrap();
    db.upsert_model_override(
        "pi",
        "opus",
        "ds",
        "deepseek-reasoner",
        Some(1),
        RouteSource::Manual,
    )
    .unwrap();

    db.save_model_map_profile("heavy", "Full combo", None)
        .unwrap();
    let saved = db.get_model_map_profile("heavy").unwrap().unwrap();
    let bundle = saved.bundle.as_ref().expect("bundle should be persisted");
    assert_eq!(bundle.tier_routes.len(), 2);
    assert_eq!(bundle.model_overrides.len(), 1);

    // Mutate all three tables to a completely different combo.
    db.apply_model_mappings_batch(&[("sonnet".into(), "glm".into(), "glm-4.5".into())], true)
        .unwrap();
    db.conn().execute("DELETE FROM tier_routes", []).unwrap();
    db.conn()
        .execute("DELETE FROM model_overrides", [])
        .unwrap();
    db.upsert_tier_route(
        "claude",
        Tier::Fast,
        "glm",
        "glm-air",
        None,
        None,
        RouteSource::Manual,
    )
    .unwrap();
    db.upsert_model_override("codex", "fast", "glm", "glm-air", None, RouteSource::Manual)
        .unwrap();

    // Merge (replace=false) keeps unrelated rows while restoring heavy's rows.
    db.switch_model_map_profile("heavy", false).unwrap();
    assert_eq!(db.list_tier_routes(None).unwrap().len(), 3);
    assert_eq!(db.list_model_overrides(None).unwrap().len(), 2);
    assert_eq!(db.get_model_mappings().unwrap()["sonnet"]["glm"], "glm-4.5");
    assert_eq!(
        db.get_model_mappings().unwrap()["sonnet"]["ds"],
        "deepseek-chat"
    );

    // Replace (replace=true) restores the exact heavy bundle.
    db.switch_model_map_profile("heavy", true).unwrap();
    let tiers = db.list_tier_routes(None).unwrap();
    assert_eq!(tiers.len(), 2);
    assert!(tiers.iter().any(|r| r.tool == "claude"
        && r.tier == Tier::Flagship
        && r.upstream_model == "deepseek-reasoner"));
    assert!(tiers
        .iter()
        .any(|r| r.tool == "*" && r.tier == Tier::Balanced && r.upstream_model == "glm-5"));
    let overrides = db.list_model_overrides(None).unwrap();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].tool, "pi");
    assert_eq!(overrides[0].client_model, "opus");
    assert_eq!(overrides[0].upstream_model, "deepseek-reasoner");
    let maps = db.get_model_mappings().unwrap();
    assert_eq!(maps.len(), 1);
    assert_eq!(maps["sonnet"]["ds"], "deepseek-chat");
}

#[test]
fn legacy_model_map_profile_without_bundle_preserves_tiers_and_overrides() {
    use crate::model_alias::{RouteSource, Tier};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let db = Database::open(&path).unwrap();
    db.conn()
        .execute(
            "INSERT INTO model_map_profiles (name, description, mappings_json, is_active, updated_at)
             VALUES ('legacy', 'Old row', '{\"sonnet\":{\"ds\":\"deepseek-chat\"}}', 0, '2026-11-29T00:00:00Z')",
            [],
        )
        .unwrap();
    db.upsert_tier_route(
        "claude",
        Tier::Flagship,
        "glm",
        "glm-5",
        None,
        None,
        RouteSource::Manual,
    )
    .unwrap();
    db.upsert_model_override("pi", "opus", "glm", "glm-5", None, RouteSource::Manual)
        .unwrap();

    let p = db.get_model_map_profile("legacy").unwrap().unwrap();
    assert!(p.bundle.is_none());

    db.switch_model_map_profile("legacy", true).unwrap();
    assert_eq!(
        db.get_model_mappings().unwrap()["sonnet"]["ds"],
        "deepseek-chat"
    );
    assert_eq!(db.list_tier_routes(None).unwrap().len(), 1);
    assert_eq!(db.list_model_overrides(None).unwrap().len(), 1);
}

#[test]
fn same_id_allowed_across_tools() {
    let db = Database::open_memory().unwrap();
    db.upsert(&sample("kimi", ToolKind::Codex)).unwrap();
    db.upsert(&sample("kimi", ToolKind::ClaudeCode)).unwrap();
    assert_eq!(db.list(None).unwrap().len(), 2);
    assert_eq!(db.list(Some(ToolKind::Codex)).unwrap().len(), 1);
}

#[test]
fn set_active_exclusive_per_tool() {
    let db = Database::open_memory().unwrap();
    db.upsert(&sample("a", ToolKind::Codex)).unwrap();
    db.upsert(&sample("b", ToolKind::Codex)).unwrap();
    db.upsert(&sample("a", ToolKind::ClaudeCode)).unwrap();
    db.set_active(ToolKind::Codex, "a").unwrap();
    db.set_active(ToolKind::Codex, "b").unwrap();
    let list = db.list(Some(ToolKind::Codex)).unwrap();
    assert!(!list.iter().find(|p| p.id == "a").unwrap().is_active);
    assert!(list.iter().find(|p| p.id == "b").unwrap().is_active);
    assert!(
        !db.get(ToolKind::ClaudeCode, "a")
            .unwrap()
            .unwrap()
            .is_active
    );
}

#[test]
fn upsert_preserves_is_active() {
    let db = Database::open_memory().unwrap();
    db.upsert(&sample("a", ToolKind::Codex)).unwrap();
    db.set_active(ToolKind::Codex, "a").unwrap();
    let mut p = sample("a", ToolKind::Codex);
    p.base_url = Some("https://changed".into());
    db.upsert(&p).unwrap();
    assert!(db.get(ToolKind::Codex, "a").unwrap().unwrap().is_active);
}

#[test]
fn delete_works() {
    let db = Database::open_memory().unwrap();
    db.upsert(&sample("a", ToolKind::Codex)).unwrap();
    db.delete(ToolKind::Codex, "a").unwrap();
    assert!(db.get(ToolKind::Codex, "a").unwrap().is_none());
}

#[test]
fn proxy_routes_crud() {
    let db = Database::open_memory().unwrap();
    assert!(db.get_routes().unwrap().is_none());
    db.set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["yy".to_string(), "bak".to_string()]);
    assert_eq!(model_override, None);
    assert_eq!(target_protocol, "chat");
    db.clear_routes().unwrap();
    assert!(db.get_routes().unwrap().is_none());
}

#[test]
fn proxy_routes_with_model_and_target() {
    let db = Database::open_memory().unwrap();
    db.set_routes(&["yy".into()], Some("gpt-5.6-luna"), "messages")
        .unwrap();
    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["yy".to_string()]);
    assert_eq!(model_override.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(target_protocol, "messages");
}

#[test]
fn proxy_routes_update_preserves_model_and_target() {
    let db = Database::open_memory().unwrap();
    db.set_routes(&["yy".into()], Some("gpt-5.6-luna"), "chat")
        .unwrap();
    // Update routes only, keeping model+target
    db.set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["yy".to_string(), "bak".to_string()]);
    // set_routes overwrites all fields; None here means model_override cleared
    assert_eq!(model_override, None);
    assert_eq!(target_protocol, "chat");
}

#[test]
fn proxy_state_migration_from_old_schema() {
    // Simulate an old v0.2 database (no model_override/target_protocol columns)
    // by creating the table manually without the new columns, then opening via
    // Database::open (which runs migrate()) and verifying defaults.
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE proxy_state (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    routes TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE providers (
                    tool TEXT NOT NULL, id TEXT NOT NULL, base_url TEXT,
                    key_ref TEXT NOT NULL, extra TEXT NOT NULL DEFAULT 'null',
                    is_active INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (tool, id)
                );
                CREATE TABLE request_logs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts TEXT NOT NULL, endpoint TEXT NOT NULL, model TEXT,
                    provider_id TEXT NOT NULL, status INTEGER NOT NULL,
                    prompt_tokens INTEGER NOT NULL DEFAULT 0,
                    completion_tokens INTEGER NOT NULL DEFAULT 0,
                    duration_ms INTEGER NOT NULL, error TEXT
                );
                INSERT INTO proxy_state (id, routes, updated_at)
                VALUES (1, '[\"old\"]', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    // Now open via Database which should run migrate() and add the columns.
    let db = Database::open(&db_path).unwrap();
    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["old".to_string()]);
    // Migration defaults: model_override None, target_protocol 'chat'
    assert_eq!(model_override, None);
    assert_eq!(target_protocol, "chat");
    // The newer columns also get safe defaults on a pre-existing row.
    assert!(db.get_route_models().unwrap().is_empty());
    assert!(!db.get_failover_4xx().unwrap());
    assert!(!db.models_merge_enabled().unwrap());
    assert!(db.get_model_routes().unwrap().is_empty());
    // And we can update with new values
    db.set_routes(&["yy".into()], Some("gpt-5.6-luna"), "messages")
        .unwrap();
    let (routes, model_override, target_protocol) = db.get_routes().unwrap().unwrap();
    assert_eq!(routes, vec!["yy".to_string()]);
    assert_eq!(model_override.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(target_protocol, "messages");
    // The old request_logs schema had no tool column; migrate() must add it.
    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T10:00:00Z".into(),
        endpoint: "chat".into(),
        model: None,
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1,
        completion_tokens: 1,
        duration_ms: 5,
        error: None,
        session_id: None,
        cost_usd_micros: 0,
        ..Default::default()
    })
    .unwrap();
    let rows = db
        .stats_since(
            "2026-01-01T00:00:00Z",
            StatsGroupBy::Provider,
            Some(&ToolKind::ClaudeCode),
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].requests, 1);
}

#[test]
fn request_log_and_stats() {
    let db = Database::open_memory().unwrap();
    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T10:00:00Z".into(),
        endpoint: "chat".into(),
        model: Some("gpt-5.6-luna".into()),
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 100,
        completion_tokens: 50,
        duration_ms: 800,
        error: None,
        session_id: None,
        cost_usd_micros: 0,
        ..Default::default()
    })
    .unwrap();
    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T11:00:00Z".into(),
        endpoint: "messages".into(),
        model: Some("claude-sonnet-4-6".into()),
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 429,
        prompt_tokens: 0,
        completion_tokens: 0,
        duration_ms: 120,
        error: Some("rate limited".into()),
        session_id: None,
        cost_usd_micros: 0,
        ..Default::default()
    })
    .unwrap();
    // F5: status=0 (upstream connection failure) should count as errors
    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T12:00:00Z".into(),
        endpoint: "chat".into(),
        model: Some("claude-sonnet-4-6".into()),
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        duration_ms: 50,
        error: Some("connection refused".into()),
        session_id: None,
        cost_usd_micros: 0,
        ..Default::default()
    })
    .unwrap();
    let rows = db
        .stats_since("2026-07-25T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].requests, 3);
    assert_eq!(rows[0].prompt_tokens, 100);
    assert_eq!(rows[0].errors, 2);
    let by_model = db
        .stats_since("2026-07-25T00:00:00Z", StatsGroupBy::Model, None)
        .unwrap();
    assert_eq!(by_model.len(), 2);
}

#[test]
fn test_request_log_with_cost_usd_micros_and_stats_aggregation() {
    let db = Database::open_memory().unwrap();
    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T10:00:00Z".into(),
        endpoint: "chat".into(),
        model: Some("claude-3-7-sonnet".into()),
        provider_id: "prov1".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 10_000,
        completion_tokens: 2_000,
        duration_ms: 500,
        error: None,
        session_id: Some("s1".into()),
        cost_usd_micros: 60_000, // 60,000 micros = $0.06
        ..Default::default()
    })
    .unwrap();

    db.insert_request_log(&RequestLog {
        ts: "2026-07-26T10:05:00Z".into(),
        endpoint: "chat".into(),
        model: Some("claude-3-7-sonnet".into()),
        provider_id: "prov1".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 5_000,
        completion_tokens: 1_000,
        duration_ms: 300,
        error: None,
        session_id: Some("s1".into()),
        cost_usd_micros: 30_000, // 30,000 micros = $0.03
        ..Default::default()
    })
    .unwrap();

    // 1. Verify recent request logs have cost_usd_micros
    let recent = db.recent_request_logs(2).unwrap();
    assert_eq!(recent[0].cost_usd_micros, 30_000);
    assert_eq!(recent[1].cost_usd_micros, 60_000);

    // 2. Verify stats_since aggregates cost_usd_micros
    let rows = db
        .stats_since("2026-07-25T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].requests, 2);
    assert_eq!(rows[0].cost_usd_micros, 90_000);
}

#[test]
fn stats_tool_filter_isolates_same_id_providers_across_tools() {
    let db = Database::open_memory().unwrap();
    let log = |tool: &str| {
        db.insert_request_log(&RequestLog {
            ts: "2026-07-26T10:00:00Z".into(),
            endpoint: "chat".into(),
            model: None,
            provider_id: "dup".into(),
            tool: tool.into(),
            status: 200,
            prompt_tokens: 10,
            completion_tokens: 0,
            duration_ms: 100,
            error: None,
            session_id: None,
            cost_usd_micros: 0,
            ..Default::default()
        })
        .unwrap();
    };
    log("claude");
    log("claude");
    log("codex");
    // Unfiltered: rows merge under the shared id.
    let all = db
        .stats_since("2026-07-25T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].requests, 3);
    // Tool-scoped: only that tool's rows count.
    let claude = db
        .stats_since(
            "2026-07-25T00:00:00Z",
            StatsGroupBy::Provider,
            Some(&ToolKind::ClaudeCode),
        )
        .unwrap();
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].requests, 2);
    let codex = db
        .stats_since(
            "2026-07-25T00:00:00Z",
            StatsGroupBy::Provider,
            Some(&ToolKind::Codex),
        )
        .unwrap();
    assert_eq!(codex.len(), 1);
    assert_eq!(codex[0].requests, 1);
    // A tool with no logs returns nothing.
    assert!(db
        .stats_since(
            "2026-07-25T00:00:00Z",
            StatsGroupBy::Provider,
            Some(&ToolKind::Aider)
        )
        .unwrap()
        .is_empty());
}

#[test]
fn request_log_serializes() {
    let log = RequestLog {
        ts: "2026-07-27T00:00:00Z".into(),
        endpoint: "chat".into(),
        model: Some("gpt-x".into()),
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1,
        completion_tokens: 2,
        duration_ms: 10,
        error: None,
        session_id: None,
        cost_usd_micros: 15,
        ..Default::default()
    };
    let v: serde_json::Value = serde_json::to_value(&log).unwrap();
    assert_eq!(v["endpoint"], "chat");
    assert_eq!(v["status"], 200);
    assert_eq!(v["cost_usd_micros"], 15);
}

#[test]
fn stats_group_by_roundtrip() {
    for b in [StatsGroupBy::Provider, StatsGroupBy::Model] {
        let s = serde_json::to_string(&b).unwrap();
        let back: StatsGroupBy = serde_json::from_str(&s).unwrap();
        let _ = back;
    }
    // Also verify field naming (default PascalCase == variant name)
    assert_eq!(
        serde_json::to_string(&StatsGroupBy::Provider).unwrap(),
        "\"Provider\""
    );
}

// ── sessions & handovers ─────────────────────────────────────────────

#[test]
fn session_sticky_lookup_and_progress() {
    let db = Database::open_memory().unwrap();
    // Nothing yet.
    assert!(db
        .find_recent_session_id("fp1", "2026-10-09T10:00:00Z")
        .unwrap()
        .is_none());
    db.insert_session("s1", "fp1", "2026-10-09T10:00:00Z", Some("hello world"))
        .unwrap();
    // Lookup takes cutoff = now - 30min: a session started at 10:00 is
    // visible while "now" <= 10:30.
    assert_eq!(
        db.find_recent_session_id("fp1", "2026-10-09T09:45:00Z")
            .unwrap()
            .as_deref(),
        Some("s1")
    );
    assert_eq!(
        db.find_recent_session_id("fp1", "2026-10-09T10:00:00Z")
            .unwrap()
            .as_deref(),
        Some("s1")
    );
    // …outside the window it does not (a fresh session is created).
    assert!(db
        .find_recent_session_id("fp1", "2026-10-09T10:00:01Z")
        .unwrap()
        .is_none());
    // Different fingerprint never matches.
    assert!(db
        .find_recent_session_id("fp2", "2026-10-09T10:30:00Z")
        .unwrap()
        .is_none());

    // Progress folding: accumulate tokens, first writer wins fields.
    db.update_session_progress(
        "s1",
        "claude",
        "kimi",
        Some("kimi-k2.5"),
        100,
        50,
        500,
        "ok",
        "2026-10-09T10:01:00Z",
    )
    .unwrap();
    db.update_session_progress(
        "s1",
        "claude",
        "kimi",
        None,
        10,
        5,
        50,
        "error",
        "2026-10-09T10:02:00Z",
    )
    .unwrap();
    let s = db.get_session("s1").unwrap().unwrap();
    assert_eq!(s.tool, "claude");
    assert_eq!(s.provider_id.as_deref(), Some("kimi"));
    assert_eq!(s.model.as_deref(), Some("kimi-k2.5")); // COALESCE keeps it
    assert_eq!(s.prompt_tokens, 110);
    assert_eq!(s.completion_tokens, 55);
    assert_eq!(s.cost_usd_micros, 550);
    assert_eq!(s.status, "error");
    assert_eq!(s.first_prompt.as_deref(), Some("hello world"));

    // Empty tool/provider must not clobber filled fields.
    db.update_session_progress("s1", "", "", None, 0, 0, 0, "ok", "2026-10-09T10:03:00Z")
        .unwrap();
    let s = db.get_session("s1").unwrap().unwrap();
    assert_eq!(s.tool, "claude");
    assert_eq!(s.provider_id.as_deref(), Some("kimi"));

    // Listing is newest first.
    db.insert_session("s2", "fp9", "2026-10-09T11:00:00Z", None)
        .unwrap();
    let list = db.list_sessions(10).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "s2");
}

#[test]
fn handover_record_and_backfill() {
    let db = Database::open_memory().unwrap();
    db.insert_handover("claude", Some("kimi"), Some("glm"), "2026-10-09T10:00:00Z")
        .unwrap();
    // Backfill attaches the most recent unattributed handover in window.
    db.backfill_handover_session("s9", "2026-10-09T09:59:00Z")
        .unwrap();
    let hs = db.list_handovers("s9").unwrap();
    assert_eq!(hs.len(), 1);
    assert_eq!(hs[0].from_model.as_deref(), Some("kimi"));
    assert_eq!(hs[0].to_model.as_deref(), Some("glm"));
    assert_eq!(hs[0].session_id.as_deref(), Some("s9"));

    // A second handover is attributed to the next session, not the old one.
    db.insert_handover(
        "claude",
        Some("glm"),
        Some("deepseek"),
        "2026-10-09T10:05:00Z",
    )
    .unwrap();
    db.backfill_handover_session("s10", "2026-10-09T10:04:00Z")
        .unwrap();
    assert_eq!(db.list_handovers("s9").unwrap().len(), 1);
    let hs = db.list_handovers("s10").unwrap();
    assert_eq!(hs.len(), 1);
    assert_eq!(hs[0].to_model.as_deref(), Some("deepseek"));

    // Backfill with a cutoff after the handover leaves it unattributed.
    db.insert_handover("claude", Some("a"), Some("b"), "2026-10-09T12:00:00Z")
        .unwrap();
    db.backfill_handover_session("s11", "2026-10-09T13:00:00Z")
        .unwrap();
    assert!(db.list_handovers("s11").unwrap().is_empty());
}

#[test]
fn handover_pending_and_injection_lifecycle() {
    let db = Database::open_memory().unwrap();
    // Insert an unattributed handover
    db.insert_handover(
        "claude",
        Some("opus"),
        Some("sonnet"),
        "2026-10-09T10:00:00Z",
    )
    .unwrap();

    // No session → refuse to claim an unattributed handover.
    assert!(db
        .find_pending_handover(None, "2026-10-09T09:50:00Z")
        .unwrap()
        .is_none());

    // Query pending handover within window
    let pending = db
        .find_pending_handover(Some("s1"), "2026-10-09T09:50:00Z")
        .unwrap()
        .expect("should find pending handover");
    assert_eq!(pending.from_model.as_deref(), Some("opus"));
    assert_eq!(pending.to_model.as_deref(), Some("sonnet"));
    assert!(!pending.injected);

    // Mark it as injected
    db.mark_handover_injected(pending.id, "s1", "2026-10-09T10:01:00Z")
        .unwrap();

    // Should no longer be pending
    let pending_after = db
        .find_pending_handover(Some("s1"), "2026-10-09T09:50:00Z")
        .unwrap();
    assert!(pending_after.is_none());

    // But list_handovers shows it as injected
    let hs = db.list_handovers("s1").unwrap();
    assert_eq!(hs.len(), 1);
    assert!(hs[0].injected);
    assert_eq!(hs[0].injected_at.as_deref(), Some("2026-10-09T10:01:00Z"));
}

#[test]
fn find_pending_handover_prefers_session_attributed() {
    let db = Database::open_memory().unwrap();
    db.insert_handover("claude", Some("a"), Some("b"), "2026-10-09T10:00:00Z")
        .unwrap();
    // Attribute the older row to s1 while leaving injected=0.
    db.backfill_handover_session("s1", "2026-10-09T09:00:00Z")
        .unwrap();
    // Newer unattributed switch — must not steal priority from s1's row.
    db.insert_handover("claude", Some("c"), Some("d"), "2026-10-09T10:01:00Z")
        .unwrap();
    let pending = db
        .find_pending_handover(Some("s1"), "2026-10-09T09:00:00Z")
        .unwrap()
        .expect("should find pending handover");
    assert_eq!(pending.session_id.as_deref(), Some("s1"));
    assert_eq!(pending.to_model.as_deref(), Some("b"));
}

#[test]
fn request_log_carries_session_id() {
    let db = Database::open_memory().unwrap();
    db.insert_request_log(&RequestLog {
        ts: "2026-10-09T10:00:00Z".into(),
        endpoint: "chat".into(),
        model: None,
        provider_id: "yy".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1,
        completion_tokens: 1,
        duration_ms: 7,
        error: None,
        session_id: Some("s1".into()),
        cost_usd_micros: 0,
        ..Default::default()
    })
    .unwrap();
    let logs = db.recent_request_logs(5).unwrap();
    assert_eq!(logs[0].session_id.as_deref(), Some("s1"));
}

#[test]
fn stats_group_by_session() {
    let db = Database::open_memory().unwrap();
    for (i, sid) in ["s1", "s1", "s2", "detached-none"].iter().enumerate() {
        let session_id = if *sid == "detached-none" {
            None
        } else {
            Some(sid.to_string())
        };
        db.insert_request_log(&RequestLog {
            ts: "2026-10-09T10:00:00Z".into(),
            endpoint: "chat".into(),
            model: None,
            provider_id: "yy".into(),
            tool: "claude".into(),
            status: 200,
            prompt_tokens: i as i64 + 1,
            completion_tokens: 0,
            duration_ms: 10,
            error: None,
            session_id,
            cost_usd_micros: 0,
            ..Default::default()
        })
        .unwrap();
    }
    let rows = db
        .stats_since("2026-01-01T00:00:00Z", StatsGroupBy::Session, None)
        .unwrap();
    // s1 (2 requests), s2, (detached)
    assert_eq!(rows.len(), 3);
    let s1 = rows.iter().find(|r| r.group == "s1").unwrap();
    assert_eq!(s1.requests, 2);
    assert_eq!(s1.prompt_tokens, 3); // 1 + 2
    assert!(rows.iter().any(|r| r.group == "(detached)"));
}

#[test]
fn test_audit_logs_crud_and_query() {
    let db = Database::open_memory().unwrap();
    let log1 = AuditLog {
        id: 0,
        ts: 1000,
        client_tool: "claude".into(),
        client_token_id: "xfade-local-claude-test".into(),
        provider_id: "kimi".into(),
        upstream_domain: "api.moonshot.cn".into(),
        upstream_model: "kimi-k2.5".into(),
        key_ref: "provider:kimi#sha256:abcd".into(),
        status_code: 200,
        duration_ms: 150,
        prompt_tokens: 50,
        completion_tokens: 20,
        failover_path: None,
    };
    let log2 = AuditLog {
        id: 0,
        ts: 2000,
        client_tool: "codex".into(),
        client_token_id: "xfade-local-codex-test".into(),
        provider_id: "deepseek".into(),
        upstream_domain: "api.deepseek.com".into(),
        upstream_model: "deepseek-coder".into(),
        key_ref: "provider:deepseek#sha256:ef01".into(),
        status_code: 502,
        duration_ms: 300,
        prompt_tokens: 100,
        completion_tokens: 0,
        failover_path: Some(r#"[{"provider":"deepseek","status":502}]"#.into()),
    };

    db.insert_audit_log(&log1).unwrap();
    db.insert_audit_log(&log2).unwrap();

    let recent = db.recent_audit_logs(10, None).unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].provider_id, "deepseek");
    assert_eq!(recent[1].provider_id, "kimi");

    let claude_only = db.recent_audit_logs(10, Some("claude")).unwrap();
    assert_eq!(claude_only.len(), 1);
    assert_eq!(claude_only[0].provider_id, "kimi");

    let exported = db.export_audit_logs(Some(1500)).unwrap();
    assert_eq!(exported.len(), 1);
    assert_eq!(exported[0].provider_id, "deepseek");
}

#[test]
fn test_egress_whitelist_and_policy() {
    let db = Database::open_memory().unwrap();

    // 1. Default policy is Registered
    assert_eq!(db.get_egress_policy().unwrap(), EgressPolicy::Registered);

    // 2. Localhost and loopback IPs are always allowed (but lookalike domains are not)
    assert!(db.is_domain_allowed("localhost").unwrap());
    assert!(db.is_domain_allowed("127.0.0.1").unwrap());
    assert!(db.is_domain_allowed("127.0.0.2").unwrap());
    assert!(db.is_domain_allowed("127.0.0.1:8080").unwrap());
    assert!(db.is_domain_allowed("http://[::1]:8080/v1").unwrap());
    assert!(db.is_domain_allowed("[::1]").unwrap());
    assert!(db.is_domain_allowed("::1").unwrap());
    assert!(!db.is_domain_allowed("127.attacker.com").unwrap());
    assert!(!db
        .is_domain_allowed("https://127.0.0.1.evil.com/v1")
        .unwrap());
    assert!(!db.is_domain_allowed("").unwrap());

    // 3. Unregistered domain is blocked in Registered mode
    assert!(!db.is_domain_allowed("api.openai.com").unwrap());
    assert!(!db.is_domain_allowed("evil.com").unwrap());

    // 4. Register provider and verify its domain is allowed
    let prov = Provider::new(
        "openai",
        ToolKind::ClaudeCode,
        Some("https://api.openai.com/v1".into()),
    );
    db.upsert(&prov).unwrap();
    assert!(db.is_domain_allowed("api.openai.com").unwrap());
    assert!(db
        .is_domain_allowed("https://api.openai.com/v1/chat/completions")
        .unwrap());
    assert!(!db.is_domain_allowed("evil.com").unwrap());

    // 5. Add custom egress domain
    db.add_egress_domain("custom.ai").unwrap();
    let list = db.list_egress_domains().unwrap();
    assert_eq!(list, vec!["custom.ai".to_string()]);
    assert!(db.is_domain_allowed("custom.ai").unwrap());
    assert!(db.is_domain_allowed("https://custom.ai:443/test").unwrap());

    // 6. Remove custom egress domain
    assert!(db.remove_egress_domain("custom.ai").unwrap());
    assert!(!db.is_domain_allowed("custom.ai").unwrap());

    // 7. Unrestricted policy allows all domains
    db.set_egress_policy(EgressPolicy::Unrestricted).unwrap();
    assert_eq!(db.get_egress_policy().unwrap(), EgressPolicy::Unrestricted);
    assert!(db.is_domain_allowed("evil.com").unwrap());
    assert!(db.is_domain_allowed("any-random-domain.org").unwrap());

    // Revert back
    db.set_egress_policy(EgressPolicy::Registered).unwrap();
    assert!(!db.is_domain_allowed("evil.com").unwrap());
}

#[test]
fn test_model_pricing_crud_and_precedence() {
    let db = Database::open_memory().unwrap();

    // Initially empty
    assert!(db.list_model_pricing().unwrap().is_empty());
    assert!(db
        .find_dynamic_model_price("claude-sonnet-5.5", None)
        .unwrap()
        .is_none());

    // 1. Upsert a synced row
    let row1 = DynamicPriceRow {
        model_pattern: "anthropic/claude-sonnet-5.5".to_string(),
        input_micros_per_m: 2_000_000,
        output_micros_per_m: 10_000_000,
        cache_read_micros_per_m: 100_000,
        cache_write_micros_per_m: 2_500_000,
        source: "synced".to_string(),
        updated_at: "2026-11-20T20:00:00Z".to_string(),
    };
    db.upsert_model_pricing(&row1).unwrap();

    // Find by full model name
    let found = db
        .find_dynamic_model_price("anthropic/claude-sonnet-5.5", None)
        .unwrap()
        .expect("should find row1");
    assert_eq!(found.input_micros_per_m, 2_000_000);
    assert_eq!(found.source, "synced");

    // Prefix match
    let found_prefix = db
        .find_dynamic_model_price("anthropic/claude-sonnet-5.5-20261101", None)
        .unwrap()
        .expect("should match prefix");
    assert_eq!(found_prefix.model_pattern, "anthropic/claude-sonnet-5.5");

    // Canonical alias match
    let found_canonical = db
        .find_dynamic_model_price("sonnet", Some("anthropic/claude-sonnet-5.5"))
        .unwrap()
        .expect("should match canonical");
    assert_eq!(found_canonical.model_pattern, "anthropic/claude-sonnet-5.5");

    // 2. Custom override wins over synced
    let row_custom = DynamicPriceRow {
        model_pattern: "claude-sonnet-5.5".to_string(),
        input_micros_per_m: 1_500_000,
        output_micros_per_m: 8_000_000,
        cache_read_micros_per_m: 50_000,
        cache_write_micros_per_m: 1_000_000,
        source: "custom".to_string(),
        updated_at: "2026-11-20T20:05:00Z".to_string(),
    };
    db.upsert_model_pricing(&row_custom).unwrap();

    // When queried with model="claude-sonnet-5.5", custom row must be returned
    let found_custom = db
        .find_dynamic_model_price("claude-sonnet-5.5", None)
        .unwrap()
        .expect("custom");
    assert_eq!(found_custom.input_micros_per_m, 1_500_000);
    assert_eq!(found_custom.source, "custom");

    // 3. Batch upsert
    let batch = vec![
        DynamicPriceRow {
            model_pattern: "gpt-6.2-astra".to_string(),
            input_micros_per_m: 8_000_000,
            output_micros_per_m: 40_000_000,
            cache_read_micros_per_m: 400_000,
            cache_write_micros_per_m: 10_000_000,
            source: "synced".to_string(),
            updated_at: "2026-11-20T20:00:00Z".to_string(),
        },
        DynamicPriceRow {
            model_pattern: "deepseek-v4.1-flash".to_string(),
            input_micros_per_m: 36_000,
            output_micros_per_m: 500_000,
            cache_read_micros_per_m: 10_000,
            cache_write_micros_per_m: 36_000,
            source: "synced".to_string(),
            updated_at: "2026-11-20T20:00:00Z".to_string(),
        },
    ];
    let inserted = db.batch_upsert_model_pricing(&batch).unwrap();
    assert_eq!(inserted, 2);
    assert_eq!(db.list_model_pricing().unwrap().len(), 4);

    // 4. Delete single custom pricing
    assert!(db.delete_model_pricing("claude-sonnet-5.5").unwrap());
    assert!(!db.delete_model_pricing("non-existent").unwrap());

    // 5. Clear all synced
    let cleared = db.clear_synced_model_pricing().unwrap();
    assert_eq!(cleared, 3);
    assert!(db.list_model_pricing().unwrap().is_empty());

    // 6. Delimiter collision check: pattern 'gpt-4' must NOT match 'gpt-4o'
    let row_gpt4 = DynamicPriceRow {
        model_pattern: "gpt-4".to_string(),
        input_micros_per_m: 30_000_000,
        output_micros_per_m: 60_000_000,
        cache_read_micros_per_m: 0,
        cache_write_micros_per_m: 0,
        source: "synced".to_string(),
        updated_at: "2026-11-20T20:00:00Z".to_string(),
    };
    db.upsert_model_pricing(&row_gpt4).unwrap();

    // Exact match
    assert!(db
        .find_dynamic_model_price("gpt-4", None)
        .unwrap()
        .is_some());
    // Hyphenated suffix match
    assert!(db
        .find_dynamic_model_price("gpt-4-turbo", None)
        .unwrap()
        .is_some());
    // Non-delimiter suffix must NOT match!
    assert!(db
        .find_dynamic_model_price("gpt-4o", None)
        .unwrap()
        .is_none());
    assert!(db
        .find_dynamic_model_price("gpt-4o-mini", None)
        .unwrap()
        .is_none());

    // Empty pattern lookup
    assert!(db.find_dynamic_model_price("", None).unwrap().is_none());
    assert!(db.find_dynamic_model_price("   ", None).unwrap().is_none());
}

#[test]
fn test_model_pricing_table_migration_from_single_pk() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    // Simulate pre-existing database with single-column PK
    conn.execute_batch(
            "CREATE TABLE model_pricing (
                model_pattern TEXT PRIMARY KEY,
                input_micros_per_m INTEGER NOT NULL,
                output_micros_per_m INTEGER NOT NULL,
                cache_read_micros_per_m INTEGER NOT NULL DEFAULT 0,
                cache_write_micros_per_m INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO model_pricing VALUES ('old-model', 100, 200, 10, 20, 'synced', '2026-01-01');",
        ).unwrap();

    let db = Database::from_connection(conn);
    db.migrate().unwrap();

    // Check compound primary key is now active
    let row_custom = DynamicPriceRow {
        model_pattern: "old-model".to_string(),
        input_micros_per_m: 50,
        output_micros_per_m: 100,
        cache_read_micros_per_m: 5,
        cache_write_micros_per_m: 10,
        source: "custom".to_string(),
        updated_at: "2026-11-20".to_string(),
    };
    db.upsert_model_pricing(&row_custom).unwrap();

    // Both rows should coexist in table
    let list = db.list_model_pricing().unwrap();
    assert_eq!(list.len(), 2);
}

#[test]
fn test_request_logs_cache_tokens_roundtrip_and_stats() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("xfade.db")).unwrap();

    db.insert_request_log(&RequestLog {
        ts: "2026-11-26T10:00:00Z".into(),
        endpoint: "messages".into(),
        model: Some("claude-sonnet-5-5".into()),
        provider_id: "devops".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1000,
        completion_tokens: 200,
        cached_prompt_tokens: 7719,
        cache_write_tokens: 500,
        duration_ms: 1200,
        ..Default::default()
    })
    .unwrap();

    let logs = db.recent_request_logs(1).unwrap();
    assert_eq!(logs[0].cached_prompt_tokens, 7719);
    assert_eq!(logs[0].cache_write_tokens, 500);

    let stats = db
        .stats_since("2026-11-26T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    assert_eq!(stats[0].cached_prompt_tokens, 7719);
    assert_eq!(stats[0].cache_write_tokens, 500);
}

#[test]
fn test_tier_routing_v2_migration_is_lossless_and_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
                "CREATE TABLE model_mappings (
                    client_model TEXT NOT NULL,
                    provider_id TEXT NOT NULL,
                    upstream_model TEXT NOT NULL,
                    PRIMARY KEY (client_model, provider_id)
                );
                CREATE TABLE model_map_profiles (
                    name TEXT PRIMARY KEY,
                    description TEXT NOT NULL DEFAULT '',
                    mappings_json TEXT NOT NULL,
                    is_active INTEGER NOT NULL DEFAULT 0,
                    updated_at TEXT NOT NULL
                );
                INSERT INTO model_mappings VALUES ('sonnet', 'devops', 'claude-sonnet-5-5');
                INSERT INTO model_mappings VALUES ('claude-sonnet-4', 'devops', 'claude-sonnet-4-legacy');
                INSERT INTO model_mappings VALUES ('claude-sonnet-5-5[1m]', 'devops', 'claude-sonnet-5-5');
                INSERT INTO model_mappings VALUES ('my-private-model', 'devops', 'upstream-priv');
                INSERT INTO model_map_profiles VALUES ('daily', 'Daily', '{}', 1, '2026-11-29T00:00:00Z');",
            )
            .unwrap();
    }

    let db = Database::open(&db_path).unwrap();
    let tiers = db.list_tier_routes(Some("*")).unwrap();
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].tier, crate::model_alias::Tier::Balanced);
    assert_eq!(tiers[0].upstream_model, "claude-sonnet-5-5");

    let overrides = db.list_model_overrides(Some("*")).unwrap();
    assert_eq!(overrides.len(), 3);
    assert!(overrides
        .iter()
        .any(|o| o.client_model == "claude-sonnet-5-5[1m]"));
    assert!(overrides
        .iter()
        .any(|o| o.client_model == "my-private-model"));
    assert!(overrides.iter().any(
        |o| o.client_model == "claude-sonnet-4" && o.upstream_model == "claude-sonnet-4-legacy"
    ));

    assert!(db.get_route_snapshot("pre-migrate-v2").unwrap().is_some());
    assert!(db
        .get_route_snapshot("preset:profile:daily")
        .unwrap()
        .is_some());

    // Re-opening must be idempotent (no duplicate rows or errors)
    drop(db);
    let db2 = Database::open(&db_path).unwrap();
    assert_eq!(db2.list_tier_routes(Some("*")).unwrap().len(), 1);
    assert_eq!(db2.list_model_overrides(Some("*")).unwrap().len(), 3);
}

#[test]
fn list_successful_provider_models_orders_by_2xx_frequency() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
    let now = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();

    for (model, status) in [
        ("claude-sonnet-4-5", 200),
        ("claude-sonnet-4-5", 200),
        ("claude-opus-4-5", 200),
        ("bad-model", 500),
    ] {
        db.insert_request_log(&RequestLog {
            ts: now.clone(),
            endpoint: "/v1/messages".into(),
            model: Some(model.into()),
            provider_id: "devops".into(),
            tool: "claude".into(),
            status,
            prompt_tokens: 10,
            completion_tokens: 5,
            cached_prompt_tokens: 0,
            cache_write_tokens: 0,
            duration_ms: 100,
            error: None,
            session_id: None,
            cost_usd_micros: 0,
            route_match_status: Some("matched".into()),
            matched_tier: None,
            match_layer: None,
        })
        .unwrap();
    }

    let map = db.list_successful_provider_models(7).unwrap();
    let models = &map["devops"];
    assert_eq!(
        models,
        &vec![
            "claude-sonnet-4-5".to_string(),
            "claude-opus-4-5".to_string()
        ]
    );
}

#[test]
fn migrate_v3_normalizes_legacy_tool_ids_and_keeps_fresher_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy-tools.sqlite");

    // Open once to create schema, then roll back migration v3 and seed legacy rows.
    let db = Database::open(&db_path).unwrap();
    {
        let conn = db.conn();
        conn.execute("DELETE FROM schema_migrations WHERE version = 3", [])
            .unwrap();
        // Legacy rows without conflict
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('open-code', 'balanced', 'p1', 'gpt-old', 1, NULL, 'preset', 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('oh-my-pi', 'fast', 'p1', 'haiku-1', 1, NULL, 'manual', 100)",
            [],
        )
        .unwrap();
        // Conflict 1: canonical row is newer (200 > 100) -> canonical wins
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('claude', 'flagship', 'p1', 'opus-canonical-new', 1, NULL, 'manual', 200)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('claude-code', 'flagship', 'p1', 'opus-legacy-old', 2, NULL, 'preset', 100)",
            [],
        )
        .unwrap();
        // Conflict 2: legacy row is newer (300 > 150) -> legacy wins
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('claude', 'balanced', 'p1', 'sonnet-canonical-old', 2, NULL, 'preset', 150)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tier_routes (tool, tier, provider_id, upstream_model, priority, weight, source, updated_at)
             VALUES ('claude-code', 'balanced', 'p1', 'sonnet-legacy-new', 1, NULL, 'manual', 300)",
            [],
        )
        .unwrap();
        // Legacy model_overrides, tool_routes, route_snapshots, request_logs
        conn.execute(
            "INSERT INTO model_overrides (tool, client_model, provider_id, upstream_model, priority, source, updated_at)
             VALUES ('open-claw', 'o3', 'p1', 'o3-pro', NULL, 'manual', 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tool_routes (tool, routes, model_override, target_protocol, updated_at)
             VALUES ('antigravity', '[\"p1\"]', NULL, 'gemini', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO route_snapshots (id, kind, tool, name, plan_json, created_at)
             VALUES ('snap-legacy', 'undo', 'claude-code', 'undo', '{}', 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO request_logs (ts, endpoint, model, provider_id, status, duration_ms, tool)
             VALUES ('2026-12-01T00:00:00Z', '/v1/messages', 'opus', 'p1', 200, 50, 'claude-code')",
            [],
        )
        .unwrap();
    }
    drop(db);

    let migrated = Database::open(&db_path).unwrap();

    // Legacy tool keys are gone
    assert!(migrated
        .list_tier_routes(Some("claude-code"))
        .unwrap()
        .is_empty());
    assert!(migrated
        .list_tier_routes(Some("open-code"))
        .unwrap()
        .is_empty());
    assert!(migrated
        .list_tier_routes(Some("oh-my-pi"))
        .unwrap()
        .is_empty());

    // Canonical rows have expected winners
    let claude_tiers = migrated.list_tier_routes(Some("claude")).unwrap();
    assert_eq!(claude_tiers.len(), 2);
    let flagship = claude_tiers
        .iter()
        .find(|r| r.tier == crate::model_alias::Tier::Flagship)
        .unwrap();
    assert_eq!(flagship.upstream_model, "opus-canonical-new");
    let balanced = claude_tiers
        .iter()
        .find(|r| r.tier == crate::model_alias::Tier::Balanced)
        .unwrap();
    assert_eq!(balanced.upstream_model, "sonnet-legacy-new");

    assert_eq!(
        migrated.list_tier_routes(Some("opencode")).unwrap()[0].upstream_model,
        "gpt-old"
    );
    assert_eq!(
        migrated.list_tier_routes(Some("omp")).unwrap()[0].upstream_model,
        "haiku-1"
    );
    assert_eq!(
        migrated.list_model_overrides(Some("openclaw")).unwrap()[0].upstream_model,
        "o3-pro"
    );
    assert!(migrated.get_tool_routes("agy").unwrap().is_some());
    assert!(migrated.get_tool_routes("antigravity").unwrap().is_none());
    assert_eq!(
        migrated
            .get_route_snapshot("snap-legacy")
            .unwrap()
            .unwrap()
            .tool,
        "claude"
    );
    assert_eq!(migrated.recent_request_logs(10).unwrap()[0].tool, "claude");

    // Idempotent reopen
    drop(migrated);
    let reopened = Database::open(&db_path).unwrap();
    assert_eq!(reopened.list_tier_routes(Some("claude")).unwrap().len(), 2);
}

#[test]
fn test_backfill_request_and_session_costs_migration() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("xfade.db");
    let db = Database::open(&db_path).unwrap();

    // Reset schema_migrations v4 to simulate a pre-v4 DB with 0-cost rows
    {
        let conn = db.conn();
        conn.execute("DELETE FROM schema_migrations WHERE version = 4", [])
            .unwrap();
    }

    // Insert request logs with cost_usd_micros = 0 for models that previously failed lookup
    db.insert_request_log(&RequestLog {
        ts: "2026-12-10T00:00:00Z".into(),
        endpoint: "chat".into(),
        model: Some("deepseek-v4-flash".into()),
        provider_id: "omini".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1_000_000,
        completion_tokens: 1_000_000,
        cached_prompt_tokens: 0,
        cache_write_tokens: 0,
        duration_ms: 100,
        error: None,
        session_id: Some("sess-backfill".into()),
        cost_usd_micros: 0,
        route_match_status: None,
        matched_tier: None,
        match_layer: None,
    })
    .unwrap();
    db.insert_request_log(&RequestLog {
        ts: "2026-12-10T00:01:00Z".into(),
        endpoint: "chat".into(),
        model: Some("glm-5-2-260617".into()),
        provider_id: "freebuff".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1_000_000,
        completion_tokens: 0,
        cached_prompt_tokens: 0,
        cache_write_tokens: 0,
        duration_ms: 50,
        error: None,
        session_id: None,
        cost_usd_micros: 0,
        route_match_status: None,
        matched_tier: None,
        match_layer: None,
    })
    .unwrap();
    // Already-recorded non-zero cost must never be overwritten
    db.insert_request_log(&RequestLog {
        ts: "2026-12-10T00:02:00Z".into(),
        endpoint: "chat".into(),
        model: Some("deepseek-v4-flash".into()),
        provider_id: "omini".into(),
        tool: "claude".into(),
        status: 200,
        prompt_tokens: 1_000_000,
        completion_tokens: 0,
        cached_prompt_tokens: 0,
        cache_write_tokens: 0,
        duration_ms: 50,
        error: None,
        session_id: None,
        cost_usd_micros: 12345,
        route_match_status: None,
        matched_tier: None,
        match_layer: None,
    })
    .unwrap();
    db.insert_session("sess-backfill", "fp-backfill", "2026-12-10T00:00:00Z", None)
        .unwrap();
    db.update_session_progress(
        "sess-backfill",
        "claude",
        "omini",
        Some("deepseek-v4-flash"),
        1_000_000,
        1_000_000,
        0,
        "ok",
        "2026-12-10T00:00:05Z",
    )
    .unwrap();
    drop(db);

    let migrated = Database::open(&db_path).unwrap();
    let stats = migrated
        .stats_since("2026-12-01T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    let omini = stats.iter().find(|r| r.group == "omini").unwrap();
    // 1M in ($0.036 = 36_000) + 1M out ($0.50 = 500_000) + preserved 12_345 = 548_345
    assert_eq!(omini.cost_usd_micros, 548_345);
    let freebuff = stats.iter().find(|r| r.group == "freebuff").unwrap();
    // glm-5-2-260617 -> glm-5.2 ($0.62/1M in = 620_000)
    assert_eq!(freebuff.cost_usd_micros, 620_000);

    let sess = migrated.get_session("sess-backfill").unwrap().unwrap();
    assert_eq!(sess.cost_usd_micros, 536_000);

    // Reopening again is a no-op
    drop(migrated);
    let reopened = Database::open(&db_path).unwrap();
    let stats_again = reopened
        .stats_since("2026-12-01T00:00:00Z", StatsGroupBy::Provider, None)
        .unwrap();
    assert_eq!(
        stats_again
            .iter()
            .find(|r| r.group == "omini")
            .unwrap()
            .cost_usd_micros,
        548_345
    );
}
