use crate::args::{CatalogCmd, RouteCmd};
use xfade_core::{Core, CoreError};

pub(crate) fn cmd_route(core: &Core, cmd: RouteCmd) -> Result<(), CoreError> {
    use xfade_core::router::plan::{ApplyOptions, CellDiffAction, SuggestStrategy};
    match cmd {
        RouteCmd::List {
            tool,
            json,
            offline,
        } => {
            let runtime = if offline {
                None
            } else {
                core.runtime_snapshot(std::time::Duration::from_millis(300))
            };
            let view = core.get_routing_matrix(&tool, runtime.as_ref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&view)?);
                return Ok(());
            }
            println!(
                "Routing matrix for '{}' (overrides: {}, redundant: {}, 7d unmatched: {})",
                view.tool,
                view.override_count,
                view.redundant_overrides.len(),
                view.recent_unmatched.len()
            );
            println!(
                "{:<12} {:<16} {:<28} {:<8} {:<8} {:<8} CIRCUIT",
                "TIER", "PROVIDER", "UPSTREAM MODEL", "PRIO", "SOURCE", "CATALOG"
            );
            println!("{}", "─".repeat(94));
            for c in &view.cells {
                let prio = c
                    .priority
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "-".into());
                let cat = if c.in_catalog { "yes" } else { "no" };
                let circuit = match c.circuit_open {
                    Some(true) => "open",
                    Some(false) => "closed",
                    None => "?",
                };
                println!(
                    "{:<12} {:<16} {:<28} {:<8} {:<8} {:<8} {}",
                    c.tier.as_str(),
                    c.provider_id,
                    c.upstream_model,
                    prio,
                    c.source.as_str(),
                    cat,
                    circuit
                );
            }
            Ok(())
        }
        RouteCmd::Explain {
            tool,
            model,
            json,
            offline,
        } => {
            let runtime = if offline {
                None
            } else {
                core.runtime_snapshot(std::time::Duration::from_millis(300))
            };
            let res = core.explain_route(&tool, &model, runtime.as_ref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
                return Ok(());
            }
            println!("Mode: {:?}", res.mode);
            if let Some(ref resolved) = res.resolved {
                println!(
                    "Model '{}' -> canonical='{}', tier={:?}, layer={}",
                    resolved.normalized.raw,
                    resolved.normalized.canonical,
                    resolved.normalized.inferred_tier,
                    resolved.matched_layer.label()
                );
            }
            for (i, e) in res.entries.iter().enumerate() {
                println!(
                    "  {}. {} -> {}",
                    i + 1,
                    e.route_id,
                    e.model_override.as_deref().unwrap_or("(passthrough)")
                );
            }
            for ex in &res.excluded {
                println!("  [excluded] {}: {:?}", ex.provider_id, ex.reason);
            }
            if let Some(ref resolved) = res.resolved {
                for step in &resolved.trace {
                    println!("  [{:?}] {}", step.stage, step.detail);
                }
            }
            Ok(())
        }
        RouteCmd::Apply {
            preset,
            tool,
            provider,
            force,
            replace,
            replace_all,
            yes,
        } => {
            let plan =
                core.build_preset_plan(&preset, &tool, replace, replace_all, Some(&provider))?;
            let opts = ApplyOptions {
                force_overwrite_manual: force,
                dry_run_days: 7,
            };
            let preview = core.preview_route_plan(&plan, &opts)?;
            for d in &preview.cell_diffs {
                match &d.action {
                    CellDiffAction::Add { after, .. } => {
                        println!("  + {}/{}: {}", d.tier.as_str(), d.provider_id, after);
                    }
                    CellDiffAction::Update { before, after, .. } => {
                        println!(
                            "  ~ {}/{}: {} -> {}",
                            d.tier.as_str(),
                            d.provider_id,
                            before,
                            after
                        );
                    }
                    CellDiffAction::Remove { before } => {
                        println!("  - {}/{}: {}", d.tier.as_str(), d.provider_id, before);
                    }
                    CellDiffAction::KeptManual {
                        current,
                        skipped_proposed,
                    } => {
                        println!(
                            "  = {}/{}: KEEP (manual: {}, skipped: {})",
                            d.tier.as_str(),
                            d.provider_id,
                            current,
                            skipped_proposed
                        );
                    }
                    CellDiffAction::Unchanged { .. } => {}
                }
            }
            for iss in &preview.issues {
                println!("  [{:?}] {}: {}", iss.severity, iss.code, iss.message);
            }
            if !yes {
                println!("Dry-run preview only; pass --yes to commit.");
                return Ok(());
            }
            let receipt = core.commit_route_plan(&plan, &opts)?;
            println!(
                "Committed {} cell(s) (skipped {} manual); undo snapshot: {}",
                receipt.applied_cells, receipt.skipped_manual_cells, receipt.undo_snapshot_id
            );
            Ok(())
        }
        RouteCmd::Suggest {
            tool,
            strategy,
            yes,
            json,
        } => {
            let strat = SuggestStrategy::parse(&strategy).ok_or_else(|| CoreError::ConfigParse {
                path: "strategy".into(),
                msg: format!(
                    "unknown strategy '{strategy}'; expected quality-first, cost-first, or local-fast-cloud-flagship"
                ),
            })?;
            let plan = core.suggest_route_plan(&tool, strat)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
                if !yes {
                    return Ok(());
                }
            } else {
                for r in &plan.rationale {
                    println!(
                        "  * {} ({:.0}%): {}",
                        r.target,
                        r.confidence * 100.0,
                        r.reason
                    );
                }
            }
            if yes {
                let receipt = core.commit_route_plan(&plan, &ApplyOptions::default())?;
                println!(
                    "Committed {} suggested cell(s); undo snapshot: {}",
                    receipt.applied_cells, receipt.undo_snapshot_id
                );
            } else if !json {
                println!("Suggestion preview only; pass --yes to commit.");
            }
            Ok(())
        }
        RouteCmd::Undo { tool, snapshot } => {
            let receipt = core.undo_route_change(&tool, snapshot.as_deref())?;
            println!(
                "Restored {} cell(s) for '{}' (new undo snapshot: {})",
                receipt.applied_cells, tool, receipt.undo_snapshot_id
            );
            Ok(())
        }
        RouteCmd::Remove {
            tool,
            tier,
            provider,
            yes,
        } => {
            use xfade_core::model_alias::Tier;
            use xfade_core::router::plan::{
                ApplyOptions, ApplyScope, PlanOrigin, RouteCellOp, RoutePlan,
            };

            let parsed_tier = match tier.trim().to_ascii_lowercase().as_str() {
                "flagship" => Tier::Flagship,
                "balanced" => Tier::Balanced,
                "fast" => Tier::Fast,
                "aux" => Tier::Aux,
                other => {
                    return Err(CoreError::ConfigParse {
                        path: "tier".into(),
                        msg: format!(
                            "unknown tier '{other}' (expected flagship, balanced, fast, or aux)"
                        ),
                    });
                }
            };
            let plan = RoutePlan {
                plan_version: 1,
                tool: tool.clone(),
                scope: ApplyScope::PartialUpsert,
                origin: PlanOrigin::Manual,
                cell_ops: vec![RouteCellOp::Remove {
                    tier: parsed_tier,
                    provider_id: provider.clone(),
                }],
                override_ops: Vec::new(),
                rationale: Vec::new(),
            };
            let opts = ApplyOptions::default();
            let preview = core.preview_route_plan(&plan, &opts)?;
            println!(
                "Preview remove {}/{} for '{}': {} diff(s), {} issue(s)",
                parsed_tier.as_str(),
                provider,
                tool,
                preview.cell_diffs.len(),
                preview.issues.len()
            );
            for issue in &preview.issues {
                println!(
                    "  [{:?}] {} ({}): {}",
                    issue.severity, issue.code, issue.target, issue.message
                );
            }
            if !yes {
                println!("Dry-run preview only; pass --yes to commit.");
                return Ok(());
            }
            let receipt = core.commit_route_plan(&plan, &opts)?;
            println!(
                "Committed removal (applied_cells={}, undo snapshot: {})",
                receipt.applied_cells, receipt.undo_snapshot_id
            );
            Ok(())
        }
        RouteCmd::ExecDiff { tool, days, json } => {
            let diffs = core.route_exec_diff(tool.as_deref(), days)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&diffs)?);
                return Ok(());
            }
            if diffs.is_empty() {
                println!("No execution plan differences across last {days} day(s).");
                return Ok(());
            }
            println!(
                "Found {} (tool, model) pair(s) with execution differences over last {days} day(s):",
                diffs.len()
            );
            for d in &diffs {
                println!("  [{}: {}]", d.tool, d.model);
                println!("    legacy: {}", d.legacy.join(" -> "));
                println!("    v2:     {}", d.v2.join(" -> "));
            }
            Ok(())
        }
    }
}

pub(crate) fn cmd_catalog(core: &Core, cmd: CatalogCmd) -> Result<(), CoreError> {
    match cmd {
        CatalogCmd::Refresh { provider } => {
            let rt = tokio::runtime::Runtime::new()
                .map_err(|e| CoreError::Proxy(format!("failed to start tokio runtime: {e}")))?;
            let report = rt.block_on(core.refresh_provider_catalog(provider.as_deref()))?;
            println!(
                "Refreshed {} catalog model(s) across {} provider(s).",
                report.total_models,
                report.providers.len()
            );
            for p in &report.providers {
                match &p.error {
                    Some(err) => println!("  - {}: error: {err}", p.provider_id),
                    None => println!("  - {}: {} model(s)", p.provider_id, p.models_count),
                }
            }
            Ok(())
        }
    }
}
