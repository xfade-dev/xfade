use crate::args::{ModelMapCmd, ModelMapProfileCmd, ModelMapTemplateCmd};
use xfade_core::{Core, CoreError};

pub(crate) fn cmd_model_map(core: &Core, cmd: ModelMapCmd) -> Result<(), CoreError> {
    match cmd {
        ModelMapCmd::Set {
            alias,
            mappings,
            force,
        } => {
            let alias = alias.trim();
            if alias.is_empty() {
                return Err(CoreError::ConfigParse {
                    path: "model-map".into(),
                    msg: "model alias cannot be empty".into(),
                });
            }
            if mappings.is_empty() {
                return Err(CoreError::ConfigParse {
                    path: "model-map".into(),
                    msg: "expected at least one <provider>=<model> mapping".into(),
                });
            }
            let mut clean_mappings = Vec::with_capacity(mappings.len());
            let mut seen = std::collections::HashSet::new();
            for (p, m) in mappings {
                let p = p.trim().to_string();
                let m = m.trim().to_string();
                if p.is_empty() || m.is_empty() {
                    return Err(CoreError::ConfigParse {
                        path: "model-map".into(),
                        msg: format!(
                            "expected <provider>=<model> with non-empty parts, got {p:?}={m:?}"
                        ),
                    });
                }
                if !seen.insert(p.clone()) {
                    return Err(CoreError::ConfigParse {
                        path: "model-map".into(),
                        msg: format!("duplicate provider '{p}' in mapping arguments"),
                    });
                }
                clean_mappings.push((p, m));
            }
            if !force {
                let known: std::collections::HashSet<String> =
                    core.list(None)?.into_iter().map(|p| p.id).collect();
                for (p, _) in &clean_mappings {
                    if p != "*" && !known.contains(p) {
                        return Err(CoreError::ProviderNotFound(format!(
                            "'{p}' (not in any tool; run `xfade ls` to list, or use `--force`)"
                        )));
                    }
                }
            }
            core.db().set_model_mappings_batch(alias, &clean_mappings)?;
            println!("Updated model mapping for alias '{alias}':");
            for (p, m) in &clean_mappings {
                println!("  {p} => {m}");
            }
            Ok(())
        }
        ModelMapCmd::Ls => {
            let mappings = core.db().get_model_mappings()?;
            if mappings.is_empty() {
                println!("(no model mappings configured; use `xfade model-map set <alias> <provider>=<model>...`)");
                return Ok(());
            }
            let mut alias_w = "ALIAS".len();
            let mut prov_w = "PROVIDER".len();
            for (alias, prov_map) in &mappings {
                alias_w = alias_w.max(alias.len());
                for prov in prov_map.keys() {
                    prov_w = prov_w.max(prov.len());
                }
            }
            alias_w += 2;
            prov_w += 2;
            println!(
                "{:<alias_w$} {:<prov_w$} UPSTREAM MODEL",
                "ALIAS", "PROVIDER"
            );
            println!("{}", "─".repeat(alias_w + prov_w + 20));
            for (alias, prov_map) in mappings {
                for (prov, target) in prov_map {
                    println!("{:<alias_w$} {:<prov_w$} {}", alias, prov, target);
                }
            }
            Ok(())
        }
        ModelMapCmd::Rm { alias, provider } => {
            let alias = alias.trim();
            let removed = core.db().remove_model_mapping(alias, provider.as_deref())?;
            if removed {
                match provider {
                    Some(p) => println!("Removed mapping for provider '{p}' from alias '{alias}'."),
                    None => println!("Removed all mappings for alias '{alias}'."),
                }
            } else {
                match provider {
                    Some(p) => {
                        println!("No mapping found for provider '{p}' under alias '{alias}'.")
                    }
                    None => println!("No mappings found for alias '{alias}'."),
                }
            }
            Ok(())
        }
        ModelMapCmd::Clear => {
            core.db().clear_model_mappings()?;
            println!("Cleared all model mappings.");
            Ok(())
        }
        ModelMapCmd::Template { cmd } => cmd_model_map_template(core, cmd),
        ModelMapCmd::Profile { cmd } => cmd_model_map_profile(core, cmd),
        ModelMapCmd::Sync {
            url,
            dry_run,
            reset,
        } => cmd_model_map_sync(core, url.as_deref(), dry_run, reset),
    }
}

pub(crate) fn cmd_model_map_sync(
    core: &Core,
    url: Option<&str>,
    dry_run: bool,
    reset: bool,
) -> Result<(), CoreError> {
    use xfade_core::model_map_templates::{
        reset_custom_templates, sync_model_map_templates_with_db, TemplateSyncSource,
    };
    if reset {
        let removed = reset_custom_templates()?;
        if removed {
            println!("Removed synced model map templates; restored built-in defaults.");
        } else {
            println!("No synced model map templates file found; already using built-in defaults.");
        }
        return Ok(());
    }
    let target = url.unwrap_or(xfade_core::proxy::DEFAULT_OPENROUTER_MODELS_URL);
    println!("Syncing model map templates from {target}...");
    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| CoreError::Proxy(format!("failed to start tokio runtime: {e}")))?;
    let res = rt.block_on(sync_model_map_templates_with_db(
        Some(core.db()),
        url,
        dry_run,
    ))?;
    let kind_str = match res.source_kind {
        TemplateSyncSource::OpenRouterCatalog => "OpenRouter catalog",
        TemplateSyncSource::RemoteManifest => "remote template manifest",
    };
    if dry_run {
        println!(
            "Dry-run ({kind_str}, {} models inspected): {} template(s) would be written to {}",
            res.models_inspected, res.templates_updated, res.output_path
        );
    } else {
        println!(
            "Synced {} template(s) from {kind_str} ({} models inspected) -> {}",
            res.templates_updated, res.models_inspected, res.output_path
        );
    }
    Ok(())
}

pub(crate) fn cmd_model_map_template(
    core: &Core,
    cmd: ModelMapTemplateCmd,
) -> Result<(), CoreError> {
    use xfade_core::model_map_templates::{
        all_templates, find_template, resolve_template_with_provider, MatchSource,
    };
    match cmd {
        ModelMapTemplateCmd::Ls => {
            let templates = all_templates();
            println!("{:<22} {:<12} {:<6} DESCRIPTION", "ID", "CLIENT", "RULES");
            println!("{}", "─".repeat(78));
            for t in templates {
                let tool = t
                    .client_tool
                    .map(|k| k.as_str().to_string())
                    .unwrap_or_else(|| "any".to_string());
                println!(
                    "{:<22} {:<12} {:<6} {}",
                    t.id,
                    tool,
                    t.rules.len(),
                    t.description
                );
            }
            Ok(())
        }
        ModelMapTemplateCmd::Apply {
            template_id,
            provider,
            probe,
            replace: _,
            merge,
            dry_run,
            save_profile,
        } => {
            let tpl = find_template(&template_id).ok_or_else(|| CoreError::ConfigParse {
                path: "model-map template".into(),
                msg: format!(
                    "unknown template '{}'; run `xfade model-map template ls`",
                    template_id
                ),
            })?;
            let provider = provider.trim().to_string();
            let target_provider = if provider == "*" {
                None
            } else {
                core.list(None)?.into_iter().find(|p| p.id == provider)
            };

            let discovered = if probe {
                let Some(p) = target_provider.as_ref() else {
                    return Err(CoreError::ProviderNotFound(format!(
                        "'{provider}' cannot be probed (must be a registered provider)"
                    )));
                };
                let (base_url, proto, key) = core
                    .resolve_probe_params(p)
                    .map_err(|e| CoreError::Proxy(format!("probe params failed: {e}")))?;
                let rt = tokio::runtime::Runtime::new()
                    .map_err(|e| CoreError::Proxy(format!("failed to start tokio runtime: {e}")))?;
                rt.block_on(xfade_core::service::probe_models_http(
                    &base_url,
                    proto,
                    key.as_deref(),
                    std::time::Duration::from_secs(5),
                ))
                .map_err(|e| CoreError::Proxy(format!("probe failed: {e}")))?
            } else {
                Vec::new()
            };

            let resolved = resolve_template_with_provider(
                &tpl,
                target_provider.as_ref(),
                &provider,
                &discovered,
            );

            println!(
                "{:<30} {:<14} {:<30} {:<10} SOURCE",
                "ALIAS", "PROVIDER", "UPSTREAM MODEL", "TIER"
            );
            println!("{}", "─".repeat(98));
            for r in &resolved {
                let src = match r.match_source {
                    MatchSource::ProbeExact => "probe_exact",
                    MatchSource::ProbeTier => "probe_tier",
                    MatchSource::Fallback => "fallback",
                    MatchSource::Unmatched => "unmatched",
                };
                let model_disp = if r.upstream_model.is_empty() {
                    "(unmatched)"
                } else {
                    r.upstream_model.as_str()
                };
                println!(
                    "{:<30} {:<14} {:<30} {:<10} {}",
                    r.client_alias,
                    r.provider_id,
                    model_disp,
                    r.tier.as_str(),
                    src
                );
            }

            if dry_run {
                println!("\n(dry-run: no changes written)");
                return Ok(());
            }

            let entries: Vec<(String, String, String)> = resolved
                .into_iter()
                .filter(|r| !r.upstream_model.trim().is_empty())
                .map(|r| (r.client_alias, r.provider_id, r.upstream_model))
                .collect();
            let count = core.db().apply_model_mappings_batch(&entries, !merge)?;
            println!(
                "\nApplied {count} rule(s) from template '{}' ({}).",
                tpl.id,
                if merge { "merge" } else { "replace" }
            );
            if let Some(prof_name) = save_profile {
                core.db().save_model_map_profile(
                    &prof_name,
                    &format!("From template {}", tpl.id),
                    None,
                )?;
                println!("Saved snapshot as profile '{}'.", prof_name.trim());
            }
            Ok(())
        }
    }
}

pub(crate) fn cmd_model_map_profile(core: &Core, cmd: ModelMapProfileCmd) -> Result<(), CoreError> {
    match cmd {
        ModelMapProfileCmd::Ls => {
            let profiles = core.db().list_model_map_profiles()?;
            if profiles.is_empty() {
                println!("(no saved profiles; use `xfade model-map profile save <name>`)");
                return Ok(());
            }
            println!(
                "{:<2} {:<20} {:<16} {:<22} DESCRIPTION",
                "", "NAME", "RULES (M/T/O)", "UPDATED"
            );
            println!("{}", "─".repeat(86));
            for p in profiles {
                let mark = if p.is_active { "*" } else { " " };
                let map_count: usize = p.mappings.values().map(|m| m.len()).sum();
                let (tier_count, ov_count) = match &p.bundle {
                    Some(b) => (b.tier_routes.len(), b.model_overrides.len()),
                    None => (0, 0),
                };
                let counts = format!("{map_count}/{tier_count}/{ov_count}");
                println!(
                    "{:<2} {:<20} {:<16} {:<22} {}",
                    mark, p.name, counts, p.updated_at, p.description
                );
            }
            Ok(())
        }
        ModelMapProfileCmd::Save { name, desc } => {
            core.db().save_model_map_profile(&name, &desc, None)?;
            println!("Saved current model mappings as profile '{}'.", name.trim());
            Ok(())
        }
        ModelMapProfileCmd::Use { name, merge } => {
            let count = core.db().switch_model_map_profile(&name, !merge)?;
            println!(
                "Switched to profile '{}' ({count} rule(s), {}).",
                name.trim(),
                if merge { "merge" } else { "replace" }
            );
            Ok(())
        }
        ModelMapProfileCmd::Rm { name } => {
            if core.db().delete_model_map_profile(&name)? {
                println!("Deleted profile '{}'.", name.trim());
            } else {
                println!("Profile '{}' not found.", name.trim());
            }
            Ok(())
        }
    }
}
