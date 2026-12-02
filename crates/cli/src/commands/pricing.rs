use crate::args::PricingCmd;
use xfade_core::{Core, CoreError};

pub(crate) fn cmd_pricing(core: &Core, cmd: Option<PricingCmd>) -> Result<(), CoreError> {
    let now_rfc3339 = || {
        use time::format_description::well_known::Rfc3339;
        time::OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
    };

    match cmd.unwrap_or(PricingCmd::List { filter: None }) {
        PricingCmd::List { filter } => {
            let filter_lower = filter.as_deref().map(|f| f.trim().to_lowercase());
            // 1. Collect built-ins
            let mut models_map: std::collections::BTreeMap<
                String,
                (i64, i64, i64, i64, &'static str, String),
            > = std::collections::BTreeMap::new();
            for (prefix, price) in xfade_core::proxy::pricing::list_builtin_catalog() {
                models_map.insert(
                    prefix.to_string(),
                    (
                        price.input_micros_per_m,
                        price.output_micros_per_m,
                        price.cache_read_micros_per_m,
                        price.cache_write_micros_per_m,
                        "builtin",
                        "-".to_string(),
                    ),
                );
            }

            // 2. Overlay synced and custom from DB (custom rows must never be overwritten by synced rows)
            let db_rows = core.db().list_model_pricing()?;
            for row in db_rows {
                let is_custom = row.source == "custom";
                let source_str = if is_custom { "custom" } else { "synced" };
                if let Some((_, _, _, _, existing_source, _)) = models_map.get(&row.model_pattern) {
                    if *existing_source == "custom" && !is_custom {
                        continue;
                    }
                }
                models_map.insert(
                    row.model_pattern,
                    (
                        row.input_micros_per_m,
                        row.output_micros_per_m,
                        row.cache_read_micros_per_m,
                        row.cache_write_micros_per_m,
                        source_str,
                        row.updated_at,
                    ),
                );
            }

            let mut count = 0;
            println!(
                "{:<32} {:>12} {:>12} {:>14} {:>14} {:<8} {:<24}",
                "MODEL",
                "INPUT ($/1M)",
                "OUTPUT ($/1M)",
                "CACHE READ",
                "CACHE WRITE",
                "SOURCE",
                "UPDATED AT"
            );
            println!("{}", "-".repeat(105));

            for (pattern, (inp, out, cr, cw, src, upd)) in models_map {
                if let Some(ref f) = filter_lower {
                    if !pattern.to_lowercase().contains(f) {
                        continue;
                    }
                }
                count += 1;
                let inp_str = format!("${:.4}", inp as f64 / 1_000_000.0);
                let out_str = format!("${:.4}", out as f64 / 1_000_000.0);
                let cr_str = format!("${:.4}", cr as f64 / 1_000_000.0);
                let cw_str = format!("${:.4}", cw as f64 / 1_000_000.0);
                println!(
                    "{:<32} {:>12} {:>12} {:>14} {:>14} {:<8} {}",
                    pattern, inp_str, out_str, cr_str, cw_str, src, upd
                );
            }
            println!("\nTotal: {} models listed.", count);
            Ok(())
        }
        PricingCmd::Sync { url } => {
            let target_url = url
                .as_deref()
                .unwrap_or(xfade_core::proxy::DEFAULT_OPENROUTER_MODELS_URL);
            println!("Syncing pricing from {target_url}...");
            let rt = tokio::runtime::Runtime::new()
                .map_err(|e| CoreError::Proxy(format!("failed to start tokio runtime: {e}")))?;
            let stats = rt.block_on(xfade_core::proxy::sync_pricing_catalog(
                core.db(),
                url.as_deref(),
            ))?;
            println!(
                "synced: {} models loaded into local catalog.",
                stats.models_synced
            );
            Ok(())
        }
        PricingCmd::Set {
            model,
            input,
            output,
            cache_read,
            cache_write,
        } => {
            let model_trimmed = model.trim().to_lowercase();
            if model_trimmed.is_empty() {
                return Err(CoreError::Proxy(
                    "model pattern cannot be empty".to_string(),
                ));
            }
            if !input.is_finite() || input < 0.0 || !output.is_finite() || output < 0.0 {
                return Err(CoreError::Proxy(
                    "pricing rates must be non-negative finite numbers".to_string(),
                ));
            }
            if let Some(cr) = cache_read {
                if !cr.is_finite() || cr < 0.0 {
                    return Err(CoreError::Proxy(
                        "cache_read rate must be a non-negative finite number".to_string(),
                    ));
                }
            }
            if let Some(cw) = cache_write {
                if !cw.is_finite() || cw < 0.0 {
                    return Err(CoreError::Proxy(
                        "cache_write rate must be a non-negative finite number".to_string(),
                    ));
                }
            }
            let input_micros = (input * 1_000_000.0).round() as i64;
            let output_micros = (output * 1_000_000.0).round() as i64;
            let cache_read_micros = cache_read
                .map(|r| (r * 1_000_000.0).round() as i64)
                .unwrap_or((input_micros as f64 * 0.1).round() as i64);
            let cache_write_micros = cache_write
                .map(|w| (w * 1_000_000.0).round() as i64)
                .unwrap_or((input_micros as f64 * 1.25).round() as i64);

            let row = xfade_core::store::db::DynamicPriceRow {
                model_pattern: model_trimmed.clone(),
                input_micros_per_m: input_micros,
                output_micros_per_m: output_micros,
                cache_read_micros_per_m: cache_read_micros,
                cache_write_micros_per_m: cache_write_micros,
                source: "custom".to_string(),
                updated_at: now_rfc3339(),
            };
            core.db().upsert_model_pricing(&row)?;

            // If pattern is namespaced (e.g. "anthropic/claude-sonnet-5.5"), also alias bare name
            if let Some((_, bare)) = model_trimmed.rsplit_once('/') {
                let bare = bare.trim();
                if !bare.is_empty() && bare != model_trimmed {
                    let mut bare_row = row.clone();
                    bare_row.model_pattern = bare.to_string();
                    let _ = core.db().upsert_model_pricing(&bare_row);
                }
            }

            println!(
                "Set custom pricing for {}: ${:.4} in / ${:.4} out per 1M tokens.",
                model, input, output
            );
            Ok(())
        }
        PricingCmd::Rm { model } => {
            let model_trimmed = model.trim().to_lowercase();
            if model_trimmed.is_empty() {
                return Err(CoreError::Proxy(
                    "model pattern cannot be empty".to_string(),
                ));
            }
            let mut deleted = core.db().delete_model_pricing(&model_trimmed)?;
            if let Some((_, bare)) = model_trimmed.rsplit_once('/') {
                let bare = bare.trim();
                if !bare.is_empty() && bare != model_trimmed {
                    deleted |= core.db().delete_model_pricing(bare)?;
                }
            }
            if deleted {
                println!("Removed custom pricing override for {model}.");
            } else {
                println!("No custom pricing override found for {model}.");
            }
            Ok(())
        }
        PricingCmd::Reset { synced } => {
            if synced {
                let cleared = core.db().clear_synced_model_pricing()?;
                println!("Cleared {cleared} synced model pricing entries.");
                Ok(())
            } else {
                Err(CoreError::Proxy(
                    "missing required flag: --synced (e.g. `xfade pricing reset --synced`)"
                        .to_string(),
                ))
            }
        }
    }
}
