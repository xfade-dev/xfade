use crate::args::EgressCmd;
use crate::commands::system::is_homebrew_install;
use crate::commands::{build_core, copy_to_clipboard, format_circuit_badge};
use xfade_core::proxy::circuit_breaker::CircuitState;
use xfade_core::{Core, CoreError, ToolKind};

pub(crate) fn cmd_audit(
    core: &Core,
    tool: Option<ToolKind>,
    limit: usize,
    export: bool,
    format: &str,
) -> Result<(), CoreError> {
    if export {
        let logs = core.export_audit_logs(None)?;
        if format.eq_ignore_ascii_case("csv") {
            println!("id,ts,client_tool,client_token_id,provider_id,upstream_domain,upstream_model,key_ref,status_code,duration_ms,prompt_tokens,completion_tokens,failover_path");
            for l in &logs {
                println!(
                    "{},{},{},{},{},{},{},{},{},{},{},{},\"{}\"",
                    l.id,
                    l.ts,
                    l.client_tool,
                    l.client_token_id,
                    l.provider_id,
                    l.upstream_domain,
                    l.upstream_model,
                    l.key_ref,
                    l.status_code,
                    l.duration_ms,
                    l.prompt_tokens,
                    l.completion_tokens,
                    l.failover_path.as_deref().unwrap_or("")
                );
            }
        } else {
            let s = serde_json::to_string_pretty(&logs).map_err(|e| CoreError::ConfigParse {
                path: "audit_export".into(),
                msg: e.to_string(),
            })?;
            println!("{s}");
        }
        return Ok(());
    }

    let logs = core.recent_audit_logs(limit, tool)?;
    println!("=== xfade Security Audit Log ===");
    if logs.is_empty() {
        println!("No audit records found.");
        return Ok(());
    }

    println!("Showing {} recent audit record(s):", logs.len());
    println!(
        "{:<19}  {:<10}  {:<12}  {:<20}  {:<18}  {:<6}  {:<6}  KEY REF",
        "TIME (UTC)", "CLIENT", "PROVIDER", "DOMAIN", "MODEL", "STATUS", "LATENCY"
    );
    println!("{}", "-".repeat(110));

    for l in &logs {
        use crossterm::style::Stylize;
        let dt = time::OffsetDateTime::from_unix_timestamp((l.ts / 1000) as i64)
            .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
        let time_str = dt
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| "-".into());
        let time_short = &time_str[..19.min(time_str.len())];

        let status_str = format!("{:>3}", l.status_code);
        let status_colored = if l.status_code < 400 {
            format!("{}", status_str.as_str().green())
        } else {
            format!("{}", status_str.as_str().red())
        };

        println!(
            "{:<19}  {:<10}  {:<12}  {:<20}  {:<18}  {}   {:>4}ms  {}",
            time_short,
            l.client_tool,
            l.provider_id,
            l.upstream_domain,
            if l.upstream_model.is_empty() {
                "-"
            } else {
                &l.upstream_model
            },
            status_colored,
            l.duration_ms,
            l.key_ref,
        );
    }
    Ok(())
}

pub(crate) fn cmd_doctor(core: &Core, fix: bool, strict: bool) -> Result<(), CoreError> {
    if fix {
        let actions = core.security_doctor_fix()?;
        if actions.is_empty() {
            println!("No security issues found to fix.");
        } else {
            println!("Remediated {} security issue(s):", actions.len());
            for a in &actions {
                println!("  ✓ {a}");
            }
            println!();
        }
    }

    let report = core.security_doctor()?;
    println!("=== xfade Security Doctor ===");
    println!(
        "Trust Status: {}",
        match report.overall_trust {
            xfade_core::security::TrustState::Guarded => "GUARDED (Zero-Raw-Key Gateway Isolated)",
            xfade_core::security::TrustState::Direct => "DIRECT (Direct Upstream Connection)",
            xfade_core::security::TrustState::Exposed => {
                "EXPOSED (Insecure Key or Permissions Detected)"
            }
        }
    );
    println!();

    println!("Tools:");
    for t in &report.tool_trust {
        let icon = match t.trust {
            xfade_core::security::TrustState::Guarded => "[GUARDED]",
            xfade_core::security::TrustState::Direct => "[DIRECT ]",
            xfade_core::security::TrustState::Exposed => "[EXPOSED]",
        };
        println!("  {:<10} {:<10} - {}", t.tool, icon, t.summary);
    }
    println!();

    println!("Security Checks:");
    for c in &report.checks {
        let badge = match c.status {
            xfade_core::security::CheckStatus::Pass => "PASS",
            xfade_core::security::CheckStatus::Warn => "WARN",
            xfade_core::security::CheckStatus::Fail => "FAIL",
        };
        println!("  [{badge}] {:<35} - {}", c.name, c.details);
    }

    if report.overall_trust == xfade_core::security::TrustState::Exposed && !fix {
        println!();
        println!("Hint: Run `xfade doctor --security --fix` to automatically remediate permissions and sanitize configs.");
    }

    println!();
    println!("Install & Runtime Health:");
    let mut had_runtime_warn = false;
    match std::env::current_exe() {
        Ok(exe) if is_homebrew_install(&exe) => {
            had_runtime_warn = true;
            println!(
                "  [WARN] binary {} is Homebrew-managed; use `brew upgrade xfade`, not `xfade self-update`",
                exe.display()
            );
        }
        Ok(exe) => {
            println!("  [PASS] binary {} is not Homebrew-managed", exe.display());
        }
        Err(_) => {
            had_runtime_warn = true;
            println!("  [WARN] could not resolve the current executable path");
        }
    }
    let cli_version = env!("CARGO_PKG_VERSION");
    let mut daemon_checked = false;
    let dd = xfade_core::daemon::data_dir(core.home());
    if let Some(cfg) = xfade_core::daemon::read(&dd) {
        daemon_checked = true;
        match xfade_core::daemon_spawner::probe_version(
            cfg.port,
            std::time::Duration::from_millis(300),
        ) {
            Some(v) if v == cli_version => {
                println!("  [PASS] daemon v{v} matches CLI v{cli_version}");
            }
            Some(v) => {
                had_runtime_warn = true;
                println!("  [WARN] daemon v{v} != CLI v{cli_version}; run `xfade serve restart`");
            }
            None => {
                had_runtime_warn = true;
                println!(
                    "  [WARN] daemon on port {} did not report a version (older build); run `xfade serve restart`",
                    cfg.port
                );
            }
        }
    }
    if !daemon_checked {
        println!("  [INFO] daemon not installed (no daemon.json); nothing to compare");
    }

    if core.active_secrets_backend() == Some(xfade_core::store::config::SecretsBackend::Keyring) {
        let log_path = core.data_dir().join("serve.log");
        if let Ok(log_content) = std::fs::read_to_string(&log_path) {
            let wait_count = log_content
                .lines()
                .filter(|l| l.contains("waiting on the OS keychain"))
                .count();
            if wait_count > 0 {
                had_runtime_warn = true;
                println!(
                    "  [WARN] serve.log recorded {wait_count} OS keychain wait(s); run `xfade doctor --fix` then `xfade serve restart`"
                );
            }
        }
    }

    if strict {
        let mut failing: Vec<String> = report
            .checks
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    xfade_core::security::CheckStatus::Warn
                        | xfade_core::security::CheckStatus::Fail
                )
            })
            .map(|c| c.name.clone())
            .collect();
        if report.overall_trust != xfade_core::security::TrustState::Guarded {
            failing.push(format!("overall trust {}", report.overall_trust));
        }
        if had_runtime_warn {
            failing.push("runtime health".into());
        }
        if !failing.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "doctor".into(),
                msg: format!("strict mode failed: {}", failing.join(", ")),
            });
        }
    }

    Ok(())
}

pub(crate) fn cmd_egress(core: &Core, cmd: Option<EgressCmd>) -> Result<(), CoreError> {
    match cmd {
        None | Some(EgressCmd::List) => {
            let policy = core.get_egress_policy()?;
            let custom_domains = core.list_egress_domains()?;
            let providers = core.list(None)?;
            let mut registered_domains: Vec<String> = providers
                .into_iter()
                .filter_map(|p| p.base_url)
                .map(|u| xfade_core::store::db::normalize_domain(&u))
                .filter(|d| !d.is_empty())
                .collect();
            registered_domains.sort();
            registered_domains.dedup();

            println!("=== xfade Outbound Egress Policy ===");
            println!("Policy Mode: {policy}");
            println!();

            println!("Registered Provider Domains (automatic):");
            if registered_domains.is_empty() {
                println!("  (none)");
            } else {
                for d in &registered_domains {
                    println!("  - {d}");
                }
            }
            println!();

            println!("Custom Allowed Domains (whitelist):");
            if custom_domains.is_empty() {
                println!("  (none)");
            } else {
                for d in &custom_domains {
                    println!("  - {d}");
                }
            }
        }
        Some(EgressCmd::Add { domain }) => {
            let norm = xfade_core::store::db::normalize_domain(&domain);
            if norm.is_empty() {
                println!("Invalid domain: '{domain}'");
                return Ok(());
            }
            core.add_egress_domain(&norm)?;
            println!("Added '{norm}' to egress whitelist.");
        }
        Some(EgressCmd::Remove { domain }) => {
            let norm = xfade_core::store::db::normalize_domain(&domain);
            if core.remove_egress_domain(&norm)? {
                println!("Removed '{norm}' from egress whitelist.");
            } else {
                println!("Domain '{norm}' was not found in egress whitelist.");
            }
        }
        Some(EgressCmd::Policy { mode }) => {
            let policy: xfade_core::store::db::EgressPolicy =
                mode.parse().map_err(|e| CoreError::ConfigParse {
                    path: "egress_policy".into(),
                    msg: e,
                })?;
            core.set_egress_policy(policy)?;
            println!("Egress policy set to '{policy}'.");
        }
    }
    Ok(())
}

pub(crate) fn cmd_status(core: &Core) -> Result<(), CoreError> {
    let trust = core
        .trust_state()
        .unwrap_or(xfade_core::security::TrustState::Guarded);
    println!("trust: {trust}");
    let routes_opt = core.db().get_routes()?;
    match &routes_opt {
        None => println!("routes: (none)"),
        Some((routes, model_override, target_protocol)) => {
            let main = &routes[0];
            let backups: Vec<&str> = routes.iter().skip(1).map(|s| s.as_str()).collect();
            if backups.is_empty() {
                println!("routes: {main}");
            } else {
                println!("routes: {main} -> {}", backups.join(" -> "));
            }
            match model_override.as_deref() {
                Some(m) => println!("model: {m}"),
                None => println!("model: (passthrough)"),
            }
            let providers = core.list(None).unwrap_or_default();
            let proto_list: Vec<String> = routes
                .iter()
                .map(|id| {
                    let proto = providers
                        .iter()
                        .find(|p| p.id == *id)
                        .map(|p| p.protocol.to_string())
                        .unwrap_or_else(|| "?".to_string());
                    format!("{id}={proto}")
                })
                .collect();
            println!("protocols: {}", proto_list.join(", "));
            println!("target: {target_protocol} (legacy fallback for chat routes; prefer 'edit --protocol')");
        }
    }
    let smart = if core.db().smart_enabled()? {
        "on"
    } else {
        "off"
    };
    println!("smart fader: {smart}");
    let route_models = core.db().get_route_models()?;
    if route_models.is_empty() {
        println!("route models: (none)");
    } else {
        println!("route models:");
        for (id, m) in &route_models {
            println!("  {id} = {m}");
        }
    }
    let model_mappings = core.db().get_model_mappings()?;
    if model_mappings.is_empty() {
        println!("model mappings: (none)");
    } else {
        println!("model mappings:");
        for (alias, prov_map) in &model_mappings {
            let entries: Vec<String> = prov_map.iter().map(|(p, m)| format!("{p}={m}")).collect();
            println!("  {alias} => {}", entries.join(", "));
        }
    }
    let failover_4xx = if core.db().get_failover_4xx()? {
        "on"
    } else {
        "off"
    };
    println!("failover 4xx: {failover_4xx}");
    let models_merge = if core.db().models_merge_enabled()? {
        "on"
    } else {
        "off"
    };
    println!("models merge: {models_merge}");
    let handover_inject = if core.db().handover_auto_inject_enabled()? {
        "on"
    } else {
        "off"
    };
    println!("handover inject: {handover_inject}");
    if let Some((root, map_json)) = core.db().latest_repo_map()? {
        let v: serde_json::Value = serde_json::from_str(&map_json).unwrap_or_default();
        let lang = v["lang"].as_str().unwrap_or("?");
        let branch = v["git"]["branch"].as_str().unwrap_or("-");
        println!("project: {root} (lang {lang}, branch {branch})");
    }

    let mut daemon_circuits = None;
    let dd = xfade_core::daemon::data_dir(core.home());
    if let Some(cfg) = xfade_core::daemon::read(&dd) {
        let url = format!("http://{}:{}/__xfade/status", cfg.host, cfg.port);
        let auth = cfg.auth_token.clone();
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            daemon_circuits = rt.block_on(async move {
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(std::time::Duration::from_millis(500))
                    .build()
                    .ok()?;
                let mut req = client.get(url);
                if let Some(t) = auth {
                    req = req.header("Authorization", format!("Bearer {t}"));
                }
                let resp = req.send().await.ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                let dto = resp
                    .json::<xfade_core::proxy::status::StatusDto>()
                    .await
                    .ok()?;
                Some(dto.circuits)
            });
        }
    }

    println!("circuits:");
    if let Some(circuits) = daemon_circuits {
        if circuits.is_empty() {
            println!("  (none)");
        } else {
            for c in circuits {
                let badge = format_circuit_badge(c.state, c.cooldown_remaining_secs);
                println!("  {}: {badge}", c.provider_id);
            }
        }
    } else if let Some((routes, _, _)) = routes_opt {
        if routes.is_empty() {
            println!("  (none)");
        } else {
            for id in routes {
                let badge = format_circuit_badge(CircuitState::Closed, None);
                println!("  {id}: {badge}");
            }
        }
    } else {
        println!("  (none)");
    }

    Ok(())
}

pub(crate) fn cmd_handover(copy: bool, raw: bool) -> Result<(), CoreError> {
    let core = build_core()?;
    let cwd = std::env::current_dir()?;
    let brief = xfade_core::sessions::handover::collect_handover(
        core.db(),
        &cwd,
        xfade_core::sessions::handover::DEFAULT_MAX_DIFF_CHARS,
    );
    let md = brief.to_markdown();

    if raw {
        println!("{md}");
        return Ok(());
    }

    if copy {
        match copy_to_clipboard(&md) {
            Ok(()) => {
                println!("✓ Handover brief copied to clipboard.");
                println!();
                println!("{md}");
            }
            Err(e) => {
                eprintln!("note: clipboard copy failed ({e}); printing brief below:\n");
                println!("{md}");
            }
        }
    } else {
        println!("{md}");
        println!();
        println!("tip: pass --copy to copy directly to clipboard, or pass --raw for piped output");
    }
    Ok(())
}
