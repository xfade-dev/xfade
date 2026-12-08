use super::*;

#[test]
fn resolve_template_prefers_probe_exact_over_tier_and_fallback() {
    let tpl = find_builtin_template("claude-code-standard").unwrap();
    let catalog = vec![
        "anthropic/claude-opus-4".to_string(),
        "anthropic/claude-sonnet-4".to_string(),
        "anthropic/claude-haiku-4-5".to_string(),
    ];
    let resolved = resolve_template_for_provider(
        &tpl,
        "openrouter",
        Some("https://openrouter.ai/api/v1"),
        &catalog,
    );
    assert_eq!(resolved.len(), 3);
    let sonnet = resolved.iter().find(|r| r.tier == Tier::Balanced).unwrap();
    assert_eq!(sonnet.upstream_model, "anthropic/claude-sonnet-4");
    assert_eq!(sonnet.match_source, MatchSource::ProbeExact);
}

#[test]
fn resolve_template_uses_probe_tier_for_heterogeneous_catalog() {
    let saver = find_builtin_template("cost-saver").unwrap();
    let catalog = vec![
        "deepseek-turbo".to_string(),
        "deepseek-reasoner".to_string(),
    ];
    let resolved =
        resolve_template_for_provider(&saver, "ds", Some("https://api.deepseek.com"), &catalog);
    let sonnet = resolved.iter().find(|r| r.tier == Tier::Balanced).unwrap();
    assert_eq!(sonnet.upstream_model, "deepseek-turbo");
    assert_eq!(sonnet.match_source, MatchSource::ProbeTier);

    // `claude-code-standard` is vendor-locked to anthropic and must not resolve to deepseek.
    let std_tpl = find_builtin_template("claude-code-standard").unwrap();
    let std_resolved =
        resolve_template_for_provider(&std_tpl, "ds", Some("https://api.deepseek.com"), &catalog);
    assert!(std_resolved
        .iter()
        .all(|r| r.match_source == MatchSource::Unmatched));
}

#[test]
fn resolve_template_falls_back_when_catalog_empty() {
    let std_tpl = find_builtin_template("claude-code-standard").unwrap();
    let ant_resolved = resolve_template_for_provider(
        &std_tpl,
        "anthropic",
        Some("https://api.anthropic.com"),
        &[],
    );
    let haiku = ant_resolved
        .iter()
        .find(|r| r.client_alias == "haiku")
        .unwrap();
    assert_eq!(haiku.upstream_model, "claude-haiku-5-5");
    assert_eq!(haiku.match_source, MatchSource::Fallback);

    let saver = find_builtin_template("cost-saver").unwrap();
    let glm_resolved = resolve_template_for_provider(
        &saver,
        "glm",
        Some("https://open.bigmodel.cn/api/anthropic"),
        &[],
    );
    let saver_haiku = glm_resolved.iter().find(|r| r.tier == Tier::Fast).unwrap();
    assert_eq!(saver_haiku.upstream_model, "glm-5.3-flash");
    assert_eq!(saver_haiku.match_source, MatchSource::Fallback);
}

#[test]
fn match_tier_prefers_newer_version_over_shorter_older_name() {
    let catalog = vec![
        "claude-sonnet-4".to_string(),
        "claude-sonnet-5.5".to_string(),
        "claude-opus-4-1".to_string(),
        "claude-opus-5.5".to_string(),
        "claude-haiku-4-5".to_string(),
        "claude-haiku-5.5".to_string(),
    ];
    assert_eq!(
        match_tier_in_catalog(Tier::Flagship, &catalog, false, None).as_deref(),
        Some("claude-opus-5.5")
    );
    assert_eq!(
        match_tier_in_catalog(Tier::Balanced, &catalog, false, None).as_deref(),
        Some("claude-sonnet-5.5")
    );
    assert_eq!(
        match_tier_in_catalog(Tier::Fast, &catalog, false, None).as_deref(),
        Some("claude-haiku-5.5")
    );
}

#[test]
fn match_preferred_prefers_newer_version_when_same_rank() {
    let patterns = vec!["claude-sonnet".to_string()];
    let catalog = vec![
        "claude-sonnet-4".to_string(),
        "claude-sonnet-4-5-20250929".to_string(),
        "claude-sonnet-5.5".to_string(),
    ];
    assert_eq!(
        match_preferred_in_catalog(&patterns, &catalog, Tier::Balanced, false, None).as_deref(),
        Some("claude-sonnet-5.5")
    );
}

#[test]
fn derive_templates_from_openrouter_updates_fallbacks_and_preferred() {
    let payload = serde_json::json!({
        "data": [
            {
                "id": "anthropic/claude-opus-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.000005" }
            },
            {
                "id": "anthropic/claude-sonnet-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.000002" }
            },
            {
                "id": "anthropic/claude-haiku-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.0000001" }
            },
            {
                "id": "deepseek/deepseek-v5-pro",
                "created": 1790000000,
                "pricing": { "prompt": "0.000001" }
            },
            {
                "id": "anthropic/claude-opus-6.0:free",
                "created": 1790000001,
                "pricing": { "prompt": "0" }
            }
        ]
    });
    let (kind, templates, inspected) =
        parse_synced_templates_payload(payload.to_string().as_bytes()).unwrap();
    assert_eq!(kind, TemplateSyncSource::OpenRouterCatalog);
    assert_eq!(inspected, 5);
    let cc = templates
        .iter()
        .find(|t| t.id == "claude-code-standard")
        .unwrap();
    let opus = cc.rules.iter().find(|r| r.client_alias == "opus").unwrap();
    assert_eq!(
        opus.vendor_fallbacks.get("anthropic").map(String::as_str),
        Some("claude-opus-6.0")
    );
    assert_eq!(
        opus.vendor_fallbacks.get("openrouter").map(String::as_str),
        Some("anthropic/claude-opus-6.0")
    );
    assert_eq!(
        opus.preferred_patterns.first().map(String::as_str),
        Some("claude-opus-6.0")
    );
}

#[test]
fn parse_synced_templates_supports_remote_manifest_array() {
    let manifest = serde_json::json!([
        {
            "id": "custom-team-template",
            "name": "Custom Team",
            "description": "Synced from remote manifest",
            "client_tool": "claude-code",
            "rules": [
                {
                    "client_alias": "sonnet",
                    "tier": "balanced",
                    "preferred_patterns": ["claude-sonnet-6.0"],
                    "vendor_fallbacks": { "anthropic": "claude-sonnet-6.0" }
                }
            ]
        }
    ]);
    let (kind, templates, inspected) =
        parse_synced_templates_payload(manifest.to_string().as_bytes()).unwrap();
    assert_eq!(kind, TemplateSyncSource::RemoteManifest);
    assert_eq!(inspected, 0);
    assert!(templates.iter().any(|t| t.id == "custom-team-template"));
    assert!(templates.iter().any(|t| t.id == "claude-code-standard"));
}

#[test]
fn infers_qwen_and_minimax_vendors_and_resolves_fallbacks() {
    assert_eq!(
        infer_vendor_key(
            "ali",
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1")
        ),
        Some("qwen")
    );
    assert_eq!(
        infer_vendor_key("mm", Some("https://api.minimax.chat/v1")),
        Some("minimax")
    );

    let tpl = find_builtin_template("cost-saver").unwrap();
    let qwen_res = resolve_template_for_provider(
        &tpl,
        "qwen",
        Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        &[],
    );
    assert_eq!(
        qwen_res
            .iter()
            .find(|r| r.tier == Tier::Fast)
            .unwrap()
            .upstream_model,
        "qwen3.8-flash"
    );

    let mm_res =
        resolve_template_for_provider(&tpl, "minimax", Some("https://api.minimax.chat/v1"), &[]);
    assert_eq!(
        mm_res
            .iter()
            .find(|r| r.tier == Tier::Fast)
            .unwrap()
            .upstream_model,
        "MiniMax-M3.1-Flash"
    );
}

#[test]
fn all_templates_ignores_corrupt_and_stale_builtin_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let corrupt_path = dir.path().join("corrupt.json");
    std::fs::write(&corrupt_path, "{not valid json!!!").unwrap();
    let from_corrupt = all_templates_from_path(Some(&corrupt_path));
    assert!(from_corrupt.iter().any(|t| t.id == "claude-code-standard"));

    // Stale snapshot attempting to overwrite built-in "claude-code-standard" with old 4-1 models
    let stale_path = dir.path().join("stale.json");
    let stale_json = serde_json::json!([
        {
            "id": "claude-code-standard",
            "name": "Stale Snapshot",
            "description": "Old",
            "client_tool": "claude-code",
            "rules": [
                {
                    "client_alias": "claude-opus-4",
                    "tier": "flagship",
                    "preferred_patterns": ["claude-opus-4-1"],
                    "vendor_fallbacks": { "anthropic": "claude-opus-4-1" }
                }
            ]
        },
        {
            "id": "user-custom-tpl",
            "name": "User Custom",
            "description": "Custom",
            "client_tool": "claude-code",
            "rules": []
        }
    ]);
    std::fs::write(&stale_path, stale_json.to_string()).unwrap();

    let merged = all_templates_from_path(Some(&stale_path));
    let cc = merged
        .iter()
        .find(|t| t.id == "claude-code-standard")
        .unwrap();
    assert_eq!(cc.rules.len(), 3);
    assert_eq!(
        cc.rules[0]
            .vendor_fallbacks
            .get("anthropic")
            .map(String::as_str),
        Some("claude-opus-5-5")
    );
    assert!(merged.iter().any(|t| t.id == "user-custom-tpl"));
}

#[test]
fn synced_templates_roundtrip_applies_for_current_version_and_expires_on_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let sync_path = dir.path().join("synced.json");

    let payload = serde_json::json!({
        "data": [
            {
                "id": "anthropic/claude-opus-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.000005" }
            },
            {
                "id": "anthropic/claude-sonnet-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.000002" }
            },
            {
                "id": "anthropic/claude-haiku-6.0",
                "created": 1790000000,
                "pricing": { "prompt": "0.0000001" }
            }
        ]
    });
    let (_, mut synced_templates, _) =
        parse_synced_templates_payload(payload.to_string().as_bytes()).unwrap();
    synced_templates.push(ModelMapTemplate {
        id: "remote-custom".into(),
        name: "Remote Custom".into(),
        description: "Synced custom".into(),
        client_tool: Some(ToolKind::ClaudeCode),
        rules: vec![],
    });
    sync::save_custom_templates_to_path(&sync_path, &synced_templates).unwrap();

    // Current binary version: synced built-in model updates AND custom templates apply!
    let loaded = all_templates_from_path(Some(&sync_path));
    let cc = loaded
        .iter()
        .find(|t| t.id == "claude-code-standard")
        .unwrap();
    let opus = cc.rules.iter().find(|r| r.client_alias == "opus").unwrap();
    assert_eq!(opus.recommended_model.as_deref(), Some("claude-opus-6.0"));
    assert_eq!(
        opus.vendor_fallbacks.get("anthropic").map(String::as_str),
        Some("claude-opus-6.0")
    );
    assert!(loaded.iter().any(|t| t.id == "remote-custom"));

    // Simulated binary upgrade: old binary_version built-in updates expire, custom stays.
    let old_env = SyncedTemplatesEnvelope {
        binary_version: "0.0.1-old".into(),
        templates: synced_templates,
    };
    std::fs::write(&sync_path, serde_json::to_string(&old_env).unwrap()).unwrap();
    let upgraded = all_templates_from_path(Some(&sync_path));
    let cc_up = upgraded
        .iter()
        .find(|t| t.id == "claude-code-standard")
        .unwrap();
    let opus_up = cc_up
        .rules
        .iter()
        .find(|r| r.client_alias == "opus")
        .unwrap();
    assert_eq!(
        opus_up
            .vendor_fallbacks
            .get("anthropic")
            .map(String::as_str),
        Some("claude-opus-5-5")
    );
    assert!(upgraded.iter().any(|t| t.id == "remote-custom"));
}

#[test]
fn resolve_template_prevents_cross_tier_downgrade_except_cost_saver() {
    let agy = builtin_templates()
        .into_iter()
        .find(|t| t.id == "agy-gemini")
        .unwrap();
    let flash_rule = agy.rules.iter().find(|r| r.tier == Tier::Fast).unwrap();
    assert_eq!(flash_rule.tier, Tier::Fast);

    // Catalog only contains a Fast model (`gemini-3.8-flash`): Flagship
    // must NOT downgrade to `gemini-3.8-flash`, falling back to Unmatched instead.
    let catalog = vec!["gemini-3.8-flash".to_string()];
    let resolved = resolve_template_for_provider(&agy, "custom-gw", None, &catalog);
    let pro_rule = resolved.iter().find(|r| r.tier == Tier::Flagship).unwrap();
    assert_ne!(pro_rule.upstream_model, "gemini-3.8-flash");
    assert_eq!(pro_rule.match_source, MatchSource::Unmatched);

    // `cost-saver` intentionally allows cross-tier downgrade to Fast/Aux models.
    let saver = builtin_templates()
        .into_iter()
        .find(|t| t.id == "cost-saver")
        .unwrap();
    let saver_resolved = resolve_template_for_provider(&saver, "custom-gw", None, &catalog);
    let saver_opus = saver_resolved
        .iter()
        .find(|r| r.tier == Tier::Flagship)
        .unwrap();
    assert_eq!(saver_opus.upstream_model, "gemini-3.8-flash");
}

#[test]
fn codex_standard_does_not_resolve_to_claude_on_relay() {
    let codex = builtin_templates()
        .into_iter()
        .find(|t| t.id == "codex-standard")
        .unwrap();
    let claude_only = vec![
        "claude-opus-5".to_string(),
        "claude-sonnet-5".to_string(),
        "claude-haiku-5-5".to_string(),
    ];
    let resolved = resolve_template_for_provider(
        &codex,
        "devops",
        Some("https://stargate.example.com/v1"),
        &claude_only,
    );
    assert!(resolved
        .iter()
        .all(|r| r.match_source == MatchSource::Unmatched && r.upstream_model.is_empty()));
}

#[test]
fn codex_standard_resolves_openai_models() {
    let codex = builtin_templates()
        .into_iter()
        .find(|t| t.id == "codex-standard")
        .unwrap();
    let catalog = vec![
        "gpt-6.2-astra".to_string(),
        "gpt-6.2-sol".to_string(),
        "gpt-6-luna".to_string(),
    ];
    let resolved = resolve_template_for_provider(
        &codex,
        "devops",
        Some("https://stargate.example.com/v1"),
        &catalog,
    );
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Flagship)
            .unwrap()
            .upstream_model,
        "gpt-6.2-astra"
    );
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Balanced)
            .unwrap()
            .upstream_model,
        "gpt-6.2-sol"
    );
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Fast)
            .unwrap()
            .upstream_model,
        "gpt-6-luna"
    );
}

#[test]
fn agy_gemini_does_not_resolve_to_claude() {
    let agy = builtin_templates()
        .into_iter()
        .find(|t| t.id == "agy-gemini")
        .unwrap();
    let claude_only = vec![
        "claude-opus-5".to_string(),
        "claude-sonnet-5".to_string(),
        "claude-haiku-5-5".to_string(),
    ];
    let resolved = resolve_template_for_provider(
        &agy,
        "devops",
        Some("https://stargate.example.com/v1"),
        &claude_only,
    );
    assert!(resolved
        .iter()
        .all(|r| r.match_source == MatchSource::Unmatched && r.upstream_model.is_empty()));
}

#[test]
fn cost_saver_still_cross_vendor() {
    let saver = builtin_templates()
        .into_iter()
        .find(|t| t.id == "cost-saver")
        .unwrap();
    let claude_only = vec!["claude-haiku-5-5".to_string()];
    let resolved = resolve_template_for_provider(
        &saver,
        "devops",
        Some("https://stargate.example.com/v1"),
        &claude_only,
    );
    assert!(resolved
        .iter()
        .any(|r| r.upstream_model == "claude-haiku-5-5"));
}

#[test]
fn resolve_existing_templates_path_prefers_primary_and_falls_back_to_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let primary = dir.path().join("primary/model_map_templates.json");
    let legacy = dir.path().join("legacy/model_map_templates.json");
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, "[]").unwrap();

    assert_eq!(
        resolve_existing_templates_path(&primary, Some(&legacy)),
        legacy
    );

    std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
    std::fs::write(&primary, "[]").unwrap();
    assert_eq!(
        resolve_existing_templates_path(&primary, Some(&legacy)),
        primary
    );
}

#[test]
fn builtin_templates_serialize_tier_matching_gui_union() {
    for tpl in builtin_templates() {
        let json = serde_json::to_value(&tpl).unwrap();
        for rule in json["rules"].as_array().unwrap() {
            let tier = rule["tier"].as_str().unwrap();
            assert!(
                matches!(tier, "flagship" | "balanced" | "fast" | "aux"),
                "unexpected serialized tier: {tier}"
            );
        }
    }
}

#[test]
fn builtin_templates_json_parses_and_covers_every_tier() {
    let parsed: Vec<ModelMapTemplate> = serde_json::from_str(BUILTIN_TEMPLATES_JSON)
        .expect("assets/model_map_templates.json must parse");
    assert!(!parsed.is_empty());
    let tiers: std::collections::HashSet<Tier> = parsed
        .iter()
        .flat_map(|tpl| tpl.rules.iter().map(|r| r.tier))
        .collect();
    for expected in [Tier::Flagship, Tier::Balanced, Tier::Fast, Tier::Aux] {
        assert!(
            tiers.contains(&expected),
            "built-in templates JSON must include rules for tier {:?}",
            expected
        );
    }
}

#[test]
fn candidate_models_for_rule_ranks_preferred_then_tier_then_rest() {
    let tpl = find_builtin_template("claude-code-standard").unwrap();
    let sonnet_rule = tpl
        .rules
        .iter()
        .find(|r| r.client_alias == "sonnet")
        .unwrap();
    let catalog = vec![
        "deepseek-chat".to_string(),
        "claude-opus-4-5".to_string(),
        "claude-sonnet-4".to_string(),
        "claude-sonnet-5-5".to_string(),
        "gpt-5".to_string(),
    ];
    let ranked = candidate_models_for_rule(&tpl, sonnet_rule, &catalog);
    assert_eq!(ranked[0], "claude-sonnet-5-5");
    assert_eq!(ranked[1], "claude-sonnet-4");
    assert!(ranked.contains(&"deepseek-chat".to_string()));
    assert_eq!(ranked.len(), catalog.len());
}

#[test]
fn resolve_template_auto_mix_routes_fast_to_local_and_flagship_to_active_cloud() {
    let tpl = find_builtin_template("claude-code-standard").unwrap();
    let mut cloud = Provider::new(
        "devops",
        ToolKind::ClaudeCode,
        Some("https://stargate.example.com".into()),
    );
    cloud.is_active = true;
    let local = Provider::new(
        "local-proxy",
        ToolKind::ClaudeCode,
        Some("http://127.0.0.1:24860".into()),
    );

    let mut catalogs = std::collections::HashMap::new();
    catalogs.insert(
        "devops".to_string(),
        vec![
            "claude-opus-5-5".to_string(),
            "claude-sonnet-5-5".to_string(),
        ],
    );
    catalogs.insert(
        "local-proxy".to_string(),
        vec!["claude-haiku-5-5".to_string()],
    );

    let resolved = resolve_template_auto_mix(&tpl, &[cloud, local], &catalogs);
    let opus = resolved.iter().find(|r| r.client_alias == "opus").unwrap();
    let haiku = resolved.iter().find(|r| r.client_alias == "haiku").unwrap();
    assert_eq!(opus.provider_id, "devops");
    assert_eq!(opus.upstream_model, "claude-opus-5-5");
    assert_eq!(haiku.provider_id, "local-proxy");
    assert_eq!(haiku.upstream_model, "claude-haiku-5-5");
}

#[test]
fn best_practice_templates_handle_real_gateway_catalog_and_unprobed_preset() {
    // 1. Codex template matches gpt-6-astra cleanly (ProbeExact) and prefers canonical gpt-6.2-sol over -azure
    let codex = find_builtin_template("codex-standard").unwrap();
    let catalog = vec![
        "gpt-6-astra".to_string(),
        "gpt-6.2-sol-azure".to_string(),
        "gpt-6.2-sol".to_string(),
        "gpt-6-luna".to_string(),
    ];
    let resolved = resolve_template_for_provider(&codex, "imported", None, &catalog);
    assert_eq!(resolved.len(), 4);
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Flagship)
            .unwrap()
            .upstream_model,
        "gpt-6-astra"
    );
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Flagship)
            .unwrap()
            .match_source,
        MatchSource::ProbeExact
    );
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.tier == Tier::Balanced)
            .unwrap()
            .upstream_model,
        "gpt-6.2-sol"
    );

    // 2. Gemini template covers all 4 tiers cleanly without falling back to gemini-2.5-*
    let agy = find_builtin_template("agy-gemini").unwrap();
    let gem_catalog = vec![
        "gemini-3.1-pro-preview".to_string(),
        "gemini-4-hydrogen".to_string(),
        "gemini-3.8-flash".to_string(),
        "gemini-2.5-pro".to_string(),
    ];
    let gem_resolved = resolve_template_for_provider(&agy, "imported", None, &gem_catalog);
    assert_eq!(
        gem_resolved
            .iter()
            .find(|r| r.tier == Tier::Flagship)
            .unwrap()
            .upstream_model,
        "gemini-3.1-pro-preview"
    );
    assert_eq!(
        gem_resolved
            .iter()
            .find(|r| r.tier == Tier::Balanced)
            .unwrap()
            .upstream_model,
        "gemini-4-hydrogen"
    );
    assert_eq!(
        gem_resolved
            .iter()
            .find(|r| r.tier == Tier::Fast)
            .unwrap()
            .upstream_model,
        "gemini-4-hydrogen"
    );
    assert_eq!(
        gem_resolved
            .iter()
            .find(|r| r.tier == Tier::Aux)
            .unwrap()
            .upstream_model,
        "gemini-3.8-flash"
    );

    // 3. Unprobed custom gateway shows best-practice preset recommendations instead of blank Unmatched
    let unprobed = resolve_template_for_provider(&codex, "imported", None, &[]);
    assert_eq!(unprobed.len(), 4);
    assert!(unprobed
        .iter()
        .all(|r| r.match_source == MatchSource::Fallback && !r.upstream_model.is_empty()));

    // 4. Cost-saver covers all 4 tiers distinctly
    let saver = find_builtin_template("cost-saver").unwrap();
    let tiers: std::collections::HashSet<Tier> = saver.rules.iter().map(|r| r.tier).collect();
    assert_eq!(tiers.len(), 4);

    // 5. Hybrid best-practice template exists and routes flagship to cloud & aux to local
    let hybrid = find_builtin_template("hybrid-flagship-aux").unwrap();
    let mut cloud = Provider::new(
        "cloud",
        ToolKind::ClaudeCode,
        Some("https://api.example.com".into()),
    );
    cloud.is_active = true;
    let local = Provider::new(
        "ollama",
        ToolKind::ClaudeCode,
        Some("http://127.0.0.1:11434".into()),
    );
    let mut cats = std::collections::HashMap::new();
    cats.insert(
        "cloud".to_string(),
        vec!["claude-opus-5-5".into(), "claude-sonnet-5-5".into()],
    );
    cats.insert("ollama".to_string(), vec!["glm-5.3-flash".into()]);
    let mix = resolve_template_auto_mix(&hybrid, &[cloud, local], &cats);
    assert_eq!(
        mix.iter()
            .find(|r| r.tier == Tier::Flagship)
            .unwrap()
            .provider_id,
        "cloud"
    );
    assert_eq!(
        mix.iter()
            .find(|r| r.tier == Tier::Aux)
            .unwrap()
            .provider_id,
        "ollama"
    );
}
