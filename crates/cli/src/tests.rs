use crate::args::{
    build_route_models, Cli, Cmd, ModelMapCmd, ModelMapProfileCmd, ModelMapTemplateCmd,
};
use crate::commands::model_map::{cmd_model_map, cmd_model_map_profile, cmd_model_map_template};
use crate::commands::provider::{model_hit, reverse_lookup};
use crate::commands::system::{
    cosign_identity, cosign_verify_args, expected_sha256, sha256_hex, signature_policy,
    SignaturePolicy,
};
use clap::CommandFactory;
use xfade_core::{Core, Provider, ToolKind};
#[test]
fn sha256_hex_matches_known_vector() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn expected_sha256_parses_sha256sum_listings() {
    let h1 = "a".repeat(64);
    let h2 = "B".repeat(64);
    let sums = format!(
            "{h1}  xfade-x86_64-unknown-linux-gnu.tar.gz\n{h2} *xfade-aarch64-apple-darwin.tar.gz\nnot-a-hash  xfade-bad.tar.gz\n"
        );
    assert_eq!(
        expected_sha256(&sums, "xfade-x86_64-unknown-linux-gnu.tar.gz"),
        Some(h1)
    );
    assert_eq!(
        expected_sha256(&sums, "xfade-aarch64-apple-darwin.tar.gz"),
        Some("b".repeat(64))
    );
    assert_eq!(expected_sha256(&sums, "xfade-bad.tar.gz"), None);
    assert_eq!(expected_sha256(&sums, "missing.tar.gz"), None);
    assert_eq!(expected_sha256("", "x"), None);
}

fn names(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn models_merge_subcommand_parses_on_off() {
    // Clap would derive `modelsmerge` without the explicit #[command(name)].
    for state in ["on", "off"] {
        Cli::command()
            .try_get_matches_from(["xfade", "proxy", "models-merge", state])
            .unwrap_or_else(|e| panic!("models-merge {state} should parse: {e}"));
    }
    assert!(Cli::command()
        .try_get_matches_from(["xfade", "proxy", "models-merge", "maybe"])
        .is_err());
}

#[test]
fn handover_inject_subcommand_parses_on_off() {
    for state in ["on", "off"] {
        Cli::command()
            .try_get_matches_from(["xfade", "proxy", "handover-inject", state])
            .unwrap_or_else(|e| panic!("handover-inject {state} should parse: {e}"));
    }
    assert!(Cli::command()
        .try_get_matches_from(["xfade", "proxy", "handover-inject", "maybe"])
        .is_err());
}

#[test]
fn build_route_models_collects_valid_entries() {
    let out = build_route_models(
        &names(&["freebuff", "omni"]),
        &kv(&[
            ("freebuff", "z-ai/glm-5.3-flash"),
            ("omni", "auto/best-fast"),
        ]),
    )
    .unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out["freebuff"], "z-ai/glm-5.3-flash");
    assert_eq!(out["omni"], "auto/best-fast");
}

#[test]
fn build_route_models_empty_raw_is_empty_map() {
    assert!(build_route_models(&names(&["yy"]), &[]).unwrap().is_empty());
}

#[test]
fn build_route_models_rejects_unknown_id() {
    let err = build_route_models(&names(&["yy"]), &kv(&[("ghost", "m")])).unwrap_err();
    assert!(err.to_string().contains("unknown provider id"), "{err}");
}

#[test]
fn build_route_models_rejects_duplicate_id() {
    let err = build_route_models(&names(&["yy"]), &kv(&[("yy", "m1"), ("yy", "m2")])).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
}

#[test]
fn build_route_models_rejects_empty_parts() {
    let err = build_route_models(&names(&["yy"]), &kv(&[("yy", "")])).unwrap_err();
    assert!(err.to_string().contains("non-empty"), "{err}");
    let err = build_route_models(&names(&["yy"]), &kv(&[("", "m")])).unwrap_err();
    assert!(err.to_string().contains("non-empty"), "{err}");
}

fn prov(id: &str, model: Option<&str>) -> Provider {
    let mut p = Provider::new(id, ToolKind::ClaudeCode, Some("https://gw".into()));
    if let Some(m) = model {
        p.extra = serde_json::json!({ "model": m });
    }
    p
}

#[test]
fn reverse_lookup_matches_id_prefix_and_extra_model() {
    let registered = vec![
        prov("kimi", Some("kimi-k2.5")),
        prov("gw2", Some("openai/gpt-5.1")),
    ];
    // id prefix: "kimi" prefixes "kimi-k2.5"
    assert_eq!(
        reverse_lookup(&registered, ToolKind::ClaudeCode, "kimi-k2.5")
            .unwrap()
            .as_deref(),
        Some("kimi")
    );
    // exact extra.model match
    assert_eq!(
        reverse_lookup(&registered, ToolKind::ClaudeCode, "openai/gpt-5.1")
            .unwrap()
            .as_deref(),
        Some("gw2")
    );
    // nothing matches
    assert_eq!(
        reverse_lookup(&registered, ToolKind::ClaudeCode, "nope").unwrap(),
        None
    );
}

#[test]
fn reverse_lookup_ambiguous_errors() {
    // "kimi-k2.5" prefix-matches both ids → ambiguity, not a silent pick.
    let registered = vec![prov("kimi", None), prov("kimi-k2", None)];
    let err = reverse_lookup(&registered, ToolKind::ClaudeCode, "kimi-k2.5").unwrap_err();
    assert!(err.to_string().contains("ambiguous"), "{err}");
}

#[test]
fn reverse_lookup_registered_wins_over_same_id_preset() {
    // The preset table also has a "kimi" entry; the registered hit must
    // dedupe it instead of reporting ambiguity.
    let registered = vec![prov("kimi", None)];
    assert_eq!(
        reverse_lookup(&registered, ToolKind::ClaudeCode, "kimi-k2.5")
            .unwrap()
            .as_deref(),
        Some("kimi")
    );
}

#[test]
fn model_hit_is_case_insensitive() {
    assert!(model_hit("Kimi", None, "kimi-k2.5"));
    assert!(model_hit("x", Some("Moonshot-K2"), "moonshot-k2"));
    assert!(!model_hit("kimi", None, "gpt-5.1"));
}

#[test]
fn test_cli_model_map_subcommand_parsing() {
    use clap::Parser;
    let cli = Cli::try_parse_from([
        "xfade",
        "model-map",
        "set",
        "sonnet",
        "anthropic=claude-3-7-sonnet",
        "*=claude-3-7-sonnet",
    ])
    .unwrap();
    match cli.cmd {
        Some(Cmd::ModelMap {
            cmd:
                ModelMapCmd::Set {
                    alias,
                    mappings,
                    force,
                },
        }) => {
            assert_eq!(alias, "sonnet");
            assert_eq!(mappings.len(), 2);
            assert!(!force);
        }
        _ => panic!("expected ModelMapCmd::Set"),
    }

    // Test mm alias and ls
    let cli_ls = Cli::try_parse_from(["xfade", "mm", "ls"]).unwrap();
    match cli_ls.cmd {
        Some(Cmd::ModelMap {
            cmd: ModelMapCmd::Ls,
        }) => {}
        _ => panic!("expected ModelMapCmd::Ls"),
    }

    // Test rm with and without provider
    let cli_rm_prov =
        Cli::try_parse_from(["xfade", "model-map", "rm", "sonnet", "anthropic"]).unwrap();
    match cli_rm_prov.cmd {
        Some(Cmd::ModelMap {
            cmd: ModelMapCmd::Rm { alias, provider },
        }) => {
            assert_eq!(alias, "sonnet");
            assert_eq!(provider.as_deref(), Some("anthropic"));
        }
        _ => panic!("expected ModelMapCmd::Rm with provider"),
    }

    let cli_rm_all = Cli::try_parse_from(["xfade", "model-map", "rm", "sonnet"]).unwrap();
    match cli_rm_all.cmd {
        Some(Cmd::ModelMap {
            cmd: ModelMapCmd::Rm { alias, provider },
        }) => {
            assert_eq!(alias, "sonnet");
            assert_eq!(provider, None);
        }
        _ => panic!("expected ModelMapCmd::Rm without provider"),
    }

    // Test clear
    let cli_clear = Cli::try_parse_from(["xfade", "model-map", "clear"]).unwrap();
    match cli_clear.cmd {
        Some(Cmd::ModelMap {
            cmd: ModelMapCmd::Clear,
        }) => {}
        _ => panic!("expected ModelMapCmd::Clear"),
    }

    // Test sync
    let cli_sync = Cli::try_parse_from([
        "xfade",
        "model-map",
        "sync",
        "--url",
        "https://example.com/models.json",
        "--dry-run",
    ])
    .unwrap();
    match cli_sync.cmd {
        Some(Cmd::ModelMap {
            cmd:
                ModelMapCmd::Sync {
                    url,
                    dry_run,
                    reset,
                },
        }) => {
            assert_eq!(url.as_deref(), Some("https://example.com/models.json"));
            assert!(dry_run);
            assert!(!reset);
        }
        _ => panic!("expected ModelMapCmd::Sync"),
    }
}

#[test]
fn test_cmd_model_map_execution_and_validation() {
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = Core::with_paths(
        &home,
        &data,
        Arc::new(xfade_core::store::secrets::MockStore::default()),
    )
    .unwrap();

    // 1. Without registered provider, set fails unless force or wildcard
    let err = cmd_model_map(
        &core,
        ModelMapCmd::Set {
            alias: "sonnet".into(),
            mappings: vec![("ghost".into(), "model-g".into())],
            force: false,
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("not in any tool"));

    // 2. Setting with force succeeds
    cmd_model_map(
        &core,
        ModelMapCmd::Set {
            alias: "sonnet".into(),
            mappings: vec![("ghost".into(), "model-g".into())],
            force: true,
        },
    )
    .unwrap();

    // 2b. Empty provider or empty model fails validation
    let err_empty = cmd_model_map(
        &core,
        ModelMapCmd::Set {
            alias: "sonnet".into(),
            mappings: vec![("ghost".into(), "   ".into())],
            force: true,
        },
    )
    .unwrap_err();
    assert!(err_empty.to_string().contains("non-empty parts"));

    // 2c. Duplicate provider in single set command fails validation
    let err_dup = cmd_model_map(
        &core,
        ModelMapCmd::Set {
            alias: "sonnet".into(),
            mappings: vec![("ghost".into(), "m1".into()), ("ghost".into(), "m2".into())],
            force: true,
        },
    )
    .unwrap_err();
    assert!(err_dup.to_string().contains("duplicate provider"));

    // 3. Setting with wildcard succeeds without force
    cmd_model_map(
        &core,
        ModelMapCmd::Set {
            alias: "sonnet".into(),
            mappings: vec![("*".into(), "fallback-sonnet".into())],
            force: false,
        },
    )
    .unwrap();

    let mappings = core.db().get_mappings_for_client_model("sonnet").unwrap();
    assert_eq!(mappings.len(), 2);
    assert_eq!(mappings.get("ghost").unwrap(), "model-g");
    assert_eq!(mappings.get("*").unwrap(), "fallback-sonnet");

    // 4. Listing works
    cmd_model_map(&core, ModelMapCmd::Ls).unwrap();

    // 5. Removing specific provider
    cmd_model_map(
        &core,
        ModelMapCmd::Rm {
            alias: "sonnet".into(),
            provider: Some("ghost".into()),
        },
    )
    .unwrap();
    assert_eq!(
        core.db()
            .get_mappings_for_client_model("sonnet")
            .unwrap()
            .len(),
        1
    );

    // 6. Clearing all
    cmd_model_map(&core, ModelMapCmd::Clear).unwrap();
    assert!(core.db().get_model_mappings().unwrap().is_empty());

    // 7. Template ls & apply (with --dry-run and --save-profile)
    cmd_model_map_template(&core, ModelMapTemplateCmd::Ls).unwrap();
    cmd_model_map_template(
        &core,
        ModelMapTemplateCmd::Apply {
            template_id: "claude-code-standard".into(),
            provider: "anthropic".into(),
            probe: false,
            replace: true,
            merge: false,
            dry_run: true,
            save_profile: None,
        },
    )
    .unwrap();
    assert!(core.db().get_model_mappings().unwrap().is_empty());

    cmd_model_map_template(
        &core,
        ModelMapTemplateCmd::Apply {
            template_id: "claude-code-standard".into(),
            provider: "anthropic".into(),
            probe: false,
            replace: true,
            merge: false,
            dry_run: false,
            save_profile: Some("ds-std".into()),
        },
    )
    .unwrap();
    assert_eq!(core.db().get_model_mappings().unwrap().len(), 3);
    assert_eq!(core.db().list_model_map_profiles().unwrap().len(), 1);

    // 8. Profile ls / save / use / rm
    cmd_model_map_profile(&core, ModelMapProfileCmd::Ls).unwrap();
    cmd_model_map(&core, ModelMapCmd::Clear).unwrap();
    cmd_model_map_profile(
        &core,
        ModelMapProfileCmd::Use {
            name: "ds-std".into(),
            merge: false,
        },
    )
    .unwrap();
    assert_eq!(core.db().get_model_mappings().unwrap().len(), 3);
    cmd_model_map_profile(
        &core,
        ModelMapProfileCmd::Rm {
            name: "ds-std".into(),
        },
    )
    .unwrap();
    assert!(core.db().list_model_map_profiles().unwrap().is_empty());
}

#[test]
fn cosign_identity_matches_release_workflow_ref() {
    let want = "https://github.com/xfade-dev/xfade/.github/workflows/release.yml@refs/tags/v0.18.3";
    assert_eq!(cosign_identity("0.18.3"), want);
    assert_eq!(cosign_identity("v0.18.3"), want);
}

#[test]
fn cosign_verify_args_pin_identity_and_issuer() {
    let args = cosign_verify_args(
        "ID",
        std::path::Path::new("/t/b.json"),
        std::path::Path::new("/t/SHA256SUMS"),
    );
    assert_eq!(
        args,
        [
            "verify-blob",
            "--bundle",
            "/t/b.json",
            "--certificate-identity",
            "ID",
            "--certificate-oidc-issuer",
            "https://token.actions.githubusercontent.com",
            "/t/SHA256SUMS",
        ]
    );
}

#[test]
fn signature_policy_table() {
    assert_eq!(signature_policy(true, false), SignaturePolicy::Verify);
    assert_eq!(signature_policy(true, true), SignaturePolicy::Verify);
    assert_eq!(
        signature_policy(false, false),
        SignaturePolicy::SkipWithNotice
    );
    assert_eq!(signature_policy(false, true), SignaturePolicy::Fail);
}
