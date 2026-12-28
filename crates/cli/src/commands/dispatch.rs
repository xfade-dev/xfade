use crate::args::{
    build_route_models, parse_set_value, BackupCmd, Cli, Cmd, ConfigCmd, ImportCmd, PerSlotModels,
    ProxyCmd, ServeCmd, SessionsCmd,
};
use crate::commands::model_map::cmd_model_map;
use crate::commands::pricing::cmd_pricing;
use crate::commands::provider::{cmd_add, cmd_run, cmd_run_instant};
use crate::commands::route::{cmd_catalog, cmd_route};
use crate::commands::security::{cmd_audit, cmd_doctor, cmd_egress, cmd_handover, cmd_status};
use crate::commands::system::self_update;
use crate::commands::{
    build_core, data_dir, parse_since, print_table, resolve_tool, resolve_tui_tool,
};
use crate::daemon;
use crate::tui;
use clap::CommandFactory;
use xfade_core::proxy::ProxyService;
use xfade_core::store::db::StatsGroupBy;
use xfade_core::{presets::presets_for, Config, CoreError, Provider, ToolKind};

pub(crate) fn run(cli: Cli) -> Result<(), CoreError> {
    let Some(cmd) = cli.cmd else {
        // Bare `xfade`: the TUI is the default facade (see docs/architecture).
        // run_tui degrades to a plain list when not on a terminal.
        let core = build_core()?;
        let tool = resolve_tui_tool(&core)?;
        return tui::run_tui(&core, tool);
    };
    match cmd {
        Cmd::Add {
            tool,
            name,
            base_url,
            key,
            key_stdin,
            key_env,
            protocol,
            sets,
            official,
            opus_model,
            sonnet_model,
            haiku_model,
        } => {
            let resolved_key =
                crate::commands::provider::resolve_key_input(key, key_stdin, key_env)?;
            cmd_add(
                tool,
                name,
                base_url,
                resolved_key,
                protocol,
                sets,
                official,
                PerSlotModels {
                    opus: opus_model,
                    sonnet: sonnet_model,
                    haiku: haiku_model,
                },
            )
        }
        Cmd::Ls { tool } => {
            let core = build_core()?;
            let list = core.list(tool)?;
            print_table(&list);
            if tool.is_none() {
                if let Ok(mappings) = core.db().get_model_mappings() {
                    if !mappings.is_empty() {
                        let aliases: Vec<String> = mappings.keys().cloned().collect();
                        println!("\nModel mappings configured: {}", aliases.join(", "));
                    }
                }
            }
            Ok(())
        }
        Cmd::Run {
            name,
            tool,
            profile,
            args,
        } => cmd_run(&name, tool, profile.as_deref(), &args),
        Cmd::Claude(o) => cmd_run_instant(ToolKind::ClaudeCode, o),
        Cmd::Codex(o) => cmd_run_instant(ToolKind::Codex, o),
        Cmd::OpenCode(o) => cmd_run_instant(ToolKind::OpenCode, o),
        Cmd::Pi(o) => cmd_run_instant(ToolKind::Pi, o),
        Cmd::OhMyPi(o) => cmd_run_instant(ToolKind::OhMyPi, o),
        Cmd::Aider(o) => cmd_run_instant(ToolKind::Aider, o),
        Cmd::Cline(o) => cmd_run_instant(ToolKind::Cline, o),
        Cmd::Hermes(o) => cmd_run_instant(ToolKind::Hermes, o),
        Cmd::OpenClaw(o) => cmd_run_instant(ToolKind::OpenClaw, o),
        Cmd::Agy(o) => cmd_run_instant(ToolKind::Agy, o),
        Cmd::Use { name, tool, direct } => {
            let core = build_core()?;
            let tool = resolve_tool(&core, &name, tool)?;
            // Special case: provider doesn't exist but matches a preset → auto-create from the preset.
            // - official: no key needed.
            // - local-proxy: key is arbitrary (the proxy replaces it with the routed provider's key).
            // - other third-party presets (kimi/glm/...): they need a real API key, so refuse to
            //   auto-create with a bogus placeholder — writing a placeholder into the tool config
            //   (e.g. ANTHROPIC_AUTH_TOKEN) breaks the tool's auth immediately.
            let exists = core.list(Some(tool))?.iter().any(|p| p.id == name);
            if !exists {
                if let Some(preset) = presets_for(tool).into_iter().find(|p| p.id == name) {
                    let is_local_proxy = name == "local-proxy";
                    if preset.is_official() || is_local_proxy {
                        let mut p = Provider::new(&name, tool, preset.base_url);
                        p.extra = preset.extra;
                        if is_local_proxy {
                            // The local-proxy preset carries no model, but OpenClaw
                            // (and Hermes) bake the model into their config. Fall back
                            // to the global default model, mirroring `add`.
                            let mut map = p.extra.as_object().cloned().unwrap_or_default();
                            if !map.contains_key("model") {
                                if let Some(m) = &core.config().model {
                                    map.insert(
                                        "model".to_string(),
                                        serde_json::Value::String(m.clone()),
                                    );
                                }
                            }
                            if !map.is_empty() {
                                p.extra = serde_json::Value::Object(map);
                            }
                            // OpenClaw requires a model to set `agents.defaults.model.primary`;
                            // without one the switch would fail and leave a half-added provider.
                            if tool == ToolKind::OpenClaw
                                && p.extra.get("model").and_then(|m| m.as_str()).is_none()
                            {
                                return Err(CoreError::ConfigParse {
                                    path: "local-proxy".into(),
                                    msg: format!(
                                        "OpenClaw needs a model to route through the local proxy.\n\
                                         First add it with a model:\n\
                                         \x20 xfade add local-proxy --tool openclaw --base-url {} --key x --set model=<model>\n\
                                         (or set a global default: xfade config set model <model>)\n\
                                         Then switch:\n\
                                         \x20 xfade use local-proxy --tool openclaw",
                                        p.base_url
                                            .as_deref()
                                            .unwrap_or("http://127.0.0.1:24860/v1")
                                    ),
                                });
                            }
                        }
                        let key = if is_local_proxy {
                            Some("xfade-local-proxy".to_string())
                        } else {
                            None
                        };
                        core.add_provider(p, key.as_deref())?;
                        println!("auto-created {tool}/{name} from preset");
                    } else {
                        return Err(CoreError::MissingApiKey(format!(
                            "'{name}' is a third-party preset and needs an API key.\n\
                             First add it with a key:\n\
                             \x20 xfade add {name} --tool {tool} --base-url {} --key-stdin\n\
                             Then switch:\n\
                             \x20 xfade use {name} --tool {tool}",
                            preset.base_url.as_deref().unwrap_or("")
                        )));
                    }
                }
            }
            core.use_provider(tool, &name, direct)?;
            println!("switched {tool} -> {name}");
            if !direct {
                let is_official = core
                    .current(tool)
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.is_official());
                if !is_official {
                    if let Ok(notice) = core.matrix_switch_notice(tool, &name) {
                        if !notice.shadowed_tiers.is_empty() {
                            let summary = notice
                                .shadowed_tiers
                                .iter()
                                .map(|(t, pids)| format!("{}->{}", t.as_str(), pids.join("/")))
                                .collect::<Vec<_>>()
                                .join(", ");
                            eprintln!(
                                "warning: tier matrix routes {summary} instead of {name} ({name} is NotInMatrix). Check with `xfade route matrix --tool {tool}` or remove stale rows with `xfade route remove`."
                            );
                        }
                        if !notice.shadowed_overrides.is_empty() {
                            let summary = notice
                                .shadowed_overrides
                                .iter()
                                .map(|(m, pids)| format!("{m}->{}", pids.join("/")))
                                .collect::<Vec<_>>()
                                .join(", ");
                            eprintln!(
                                "warning: model overrides route {summary} instead of {name} ({name} is NotInMatrix). Check with `xfade route explain {tool} <model>`."
                            );
                        }
                        if !notice.ignored_outside_providers.is_empty() {
                            println!(
                                "note: ignored matrix rows outside tool routes ({}); requests follow {tool} routes starting with {name}",
                                notice.ignored_outside_providers.join(", ")
                            );
                        }
                    }
                }
            }
            if tool == ToolKind::Agy {
                if let Ok(Some(cur)) = core.current(ToolKind::Agy) {
                    if !cur.is_official() {
                        println!(
                            "note: agy reads GOOGLE_GEMINI_BASE_URL and GEMINI_API_KEY from env; launch with `xfade agy {name}` (or `xfade run {name} --tool agy`) instead of bare `agy`"
                        );
                    }
                }
            }
            Ok(())
        }
        Cmd::Current => {
            let core = build_core()?;
            for t in ToolKind::ALL {
                match core.current(t)? {
                    Some(p) => println!(
                        "{t}: {} ({})",
                        p.id,
                        p.base_url.as_deref().unwrap_or("official")
                    ),
                    None => println!("{t}: (none)"),
                }
            }
            Ok(())
        }
        Cmd::Status => {
            let core = build_core()?;
            cmd_status(&core)?;
            Ok(())
        }
        Cmd::Doctor {
            security: _,
            fix,
            strict,
        } => {
            let core = build_core()?;
            cmd_doctor(&core, fix, strict)?;
            Ok(())
        }
        Cmd::Audit {
            tool,
            limit,
            export,
            format,
        } => {
            let core = build_core()?;
            cmd_audit(&core, tool, limit, export, &format)?;
            Ok(())
        }
        Cmd::Egress { cmd } => {
            let core = build_core()?;
            cmd_egress(&core, cmd)?;
            Ok(())
        }
        Cmd::ModelMap { cmd } => {
            let core = build_core()?;
            cmd_model_map(&core, cmd)?;
            Ok(())
        }
        Cmd::Route { cmd } => {
            let core = build_core()?;
            cmd_route(&core, cmd)?;
            Ok(())
        }
        Cmd::Catalog { cmd } => {
            let core = build_core()?;
            cmd_catalog(&core, cmd)?;
            Ok(())
        }
        Cmd::Rm { name, tool } => {
            let core = build_core()?;
            let tool = resolve_tool(&core, &name, tool)?;
            core.remove(tool, &name)?;
            println!("removed {tool}/{name}");
            Ok(())
        }
        Cmd::Presets => {
            for t in ToolKind::ALL {
                println!("[{t}]");
                for p in presets_for(t) {
                    println!(
                        "  {:<12} {:<20} {}",
                        p.id,
                        p.label,
                        p.base_url.unwrap_or_else(|| "(official)".to_string())
                    );
                }
            }
            Ok(())
        }
        Cmd::Config { cmd } => {
            match cmd {
                None => {
                    let dir = data_dir()?;
                    let cfg = Config::load(&dir);
                    println!("secrets: {}", cfg.secrets);
                    println!("keychain_allow_all: {}", cfg.keychain_allow_all);
                    println!("require_client_token: {}", cfg.require_client_token);
                    match cfg.ttft_timeout_secs {
                        Some(s) => println!("ttft_timeout_secs: {s}"),
                        None => println!(
                            "ttft_timeout_secs: {} (default)",
                            xfade_core::proxy::robustness::DEFAULT_TTFT_TIMEOUT_SECS
                        ),
                    }
                    match cfg.idle_timeout_secs {
                        Some(s) => println!("idle_timeout_secs: {s}"),
                        None => println!(
                            "idle_timeout_secs: {} (default)",
                            xfade_core::proxy::robustness::DEFAULT_IDLE_TIMEOUT_SECS
                        ),
                    }
                    println!("base_url: {}", cfg.base_url.as_deref().unwrap_or("(unset)"));
                    println!("model: {}", cfg.model.as_deref().unwrap_or("(unset)"));
                    println!("api: {}", cfg.api.as_deref().unwrap_or("(unset)"));
                    let api_key = build_core()?.global_api_key();
                    match api_key {
                        Some(_) => println!("api_key: (set)"),
                        None => println!("api_key: (unset)"),
                    }
                    Ok(())
                }
                Some(ConfigCmd::Set { key, value }) => {
                    let core = build_core()?;
                    match key.as_str() {
                        "secrets" => {
                            core.update_config(Some(&value), None, None, None)?;
                        }
                        "base_url" => {
                            core.update_config(None, Some(&value), None, None)?;
                        }
                        "model" => {
                            core.update_config(None, None, Some(&value), None)?;
                        }
                        "api" => {
                            core.update_config(None, None, None, Some(&value))?;
                        }
                        "api_key" => {
                            core.set_global_api_key(&value)?;
                        }
                        "keychain_allow_all" => {
                            let allow_all =
                                value.parse::<bool>().map_err(|_| CoreError::ConfigParse {
                                    path: "keychain_allow_all".into(),
                                    msg: format!("invalid boolean '{value}' (expected true|false)"),
                                })?;
                            core.set_keychain_allow_all(allow_all)?;
                        }
                        "require_client_token" => {
                            let required =
                                value.parse::<bool>().map_err(|_| CoreError::ConfigParse {
                                    path: "require_client_token".into(),
                                    msg: format!("invalid boolean '{value}' (expected true|false)"),
                                })?;
                            core.set_require_client_token(required)?;
                            println!("restart the daemon (`xfade serve restart`) for this to take effect");
                        }
                        "ttft_timeout_secs" | "idle_timeout_secs" => {
                            let trimmed = value.trim();
                            let parsed = if trimmed.is_empty()
                                || trimmed.eq_ignore_ascii_case("default")
                            {
                                None
                            } else {
                                let secs =
                                trimmed.parse::<u64>().map_err(|_| CoreError::ConfigParse {
                                    path: key.clone(),
                                    msg: format!(
                                        "invalid seconds '{value}' (expected integer >= 1 or 'default')"
                                    ),
                                })?;
                                Some(secs)
                            };
                            if key == "ttft_timeout_secs" {
                                core.set_ttft_timeout_secs(parsed)?;
                            } else {
                                core.set_idle_timeout_secs(parsed)?;
                            }
                        }
                        other => {
                            return Err(CoreError::ConfigParse {
                            path: other.to_string(),
                            msg: "unknown config key (expected: secrets|keychain_allow_all|require_client_token|ttft_timeout_secs|idle_timeout_secs|base_url|model|api|api_key)".into(),
                        });
                        }
                    }
                    println!("set {key} = {value}");
                    Ok(())
                }
            }
        }
        Cmd::Edit {
            name,
            tool,
            base_url,
            protocol,
            key,
            key_stdin,
            key_env,
            sets,
            opus_model,
            sonnet_model,
            haiku_model,
        } => {
            let resolved_key =
                crate::commands::provider::resolve_key_input(key, key_stdin, key_env)?;
            let core = build_core()?;
            let tool = resolve_tool(&core, &name, tool)?;
            let mut p = core
                .list(Some(tool))?
                .into_iter()
                .find(|p| p.id == name)
                .ok_or_else(|| CoreError::ProviderNotFound(format!("{tool}/{name}")))?;
            if let Some(url) = base_url {
                p.base_url = Some(url);
            }
            if let Some(proto) = protocol {
                p.protocol = proto;
            }
            let mut map = p.extra.as_object().cloned().unwrap_or_default();
            for (k, v) in sets {
                map.insert(k, parse_set_value(&v));
            }
            let slots = PerSlotModels {
                opus: opus_model,
                sonnet: sonnet_model,
                haiku: haiku_model,
            };
            for (k, v) in slots.entries(tool)? {
                map.insert(k, v);
            }
            if !map.is_empty() {
                p.extra = serde_json::Value::Object(map);
            }
            core.update_provider_and_reapply(&p, resolved_key.as_deref())?;
            println!("updated {tool}/{name}");
            Ok(())
        }
        Cmd::Import { tool, source } => {
            let core = build_core()?;
            match source {
                Some(ImportCmd::CcSwitch { path, dry_run }) => {
                    let report = xfade_core::import_cc_switch::import_cc_switch(
                        &core,
                        path.as_deref(),
                        dry_run,
                    )?;
                    let mode = if report.dry_run {
                        "dry-run preview"
                    } else {
                        "import complete"
                    };
                    println!(
                        "CC Switch {mode}: {} ({} {}, {} skipped, {} key(s) {})",
                        report.source_db.display(),
                        report.imported_count(),
                        if report.dry_run {
                            "would import"
                        } else {
                            "imported"
                        },
                        report.skipped_count(),
                        report.keys_migrated_count(),
                        if report.dry_run {
                            "detected"
                        } else {
                            "moved to secret store"
                        },
                    );
                    for entry in &report.entries {
                        let tool_label = entry
                            .tool
                            .map(|t| t.as_str().to_string())
                            .unwrap_or_else(|| entry.app_type.clone());
                        let detail = match &entry.note {
                            Some(n) => n.clone(),
                            None => {
                                let url = entry.base_url.as_deref().unwrap_or("(no base url)");
                                let key_tag = if entry.has_key {
                                    "key=secret-store"
                                } else {
                                    "key=none"
                                };
                                if entry.model_slots.is_empty() {
                                    format!("{url} [{key_tag}]")
                                } else {
                                    format!(
                                        "{url} [{key_tag}] slots={}",
                                        entry.model_slots.join(",")
                                    )
                                }
                            }
                        };
                        println!(
                            "  {:<12} {:<10} {:<20} {}",
                            entry.status, tool_label, entry.id, detail
                        );
                    }
                    println!(
                        "\nNext step: run `xfade doctor --security` to verify zero raw keys in tool configs.\n\
                         Once verified, back up and remove the plaintext CC Switch database if you no longer need it."
                    );
                    Ok(())
                }
                None => {
                    let tools: Vec<ToolKind> =
                        tool.map_or_else(|| ToolKind::ALL.to_vec(), |t| vec![t]);
                    for t in tools {
                        match core.import(t)? {
                            Some(p) => println!(
                                "imported {t} snapshot: {}",
                                p.base_url.as_deref().unwrap_or("(no base url in config)")
                            ),
                            None => println!("{t}: nothing to import"),
                        }
                    }
                    Ok(())
                }
            }
        }
        Cmd::Backup { cmd } => match cmd {
            BackupCmd::Ls { tool } => {
                let core = build_core()?;
                for b in core.backups(tool)? {
                    println!("{}", b.display());
                }
                Ok(())
            }
            BackupCmd::Restore { tool, file } => {
                let core = build_core()?;
                core.restore_backup(tool, &file)?;
                println!("restored {}", file.display());
                Ok(())
            }
        },
        Cmd::Completion { shell } => {
            let mut cmd = Cli::command();
            let name = cmd.get_name().to_string();
            clap_complete::generate(shell, &mut cmd, name, &mut std::io::stdout());
            Ok(())
        }
        Cmd::Serve {
            port,
            host,
            auth_token,
            auth_token_file,
            ttft_timeout,
            cmd,
        } => match cmd {
            None => {
                if ttft_timeout == Some(0) {
                    return Err(CoreError::ConfigParse {
                        path: "ttft_timeout".into(),
                        msg: "must be >= 1 second".into(),
                    });
                }
                let auth_token = match auth_token_file {
                    Some(p) => {
                        let t = std::fs::read_to_string(&p).map_err(|e| {
                            CoreError::Proxy(format!("read --auth-token-file {}: {e}", p.display()))
                        })?;
                        Some(t.trim().to_string())
                    }
                    None => auth_token,
                };
                let core = build_core()?;
                // Warm the repo_maps cache with the daemon's cwd so
                // `xfade proxy status` can show the served project. Signal-
                // free directories are not cached (analyze() skips them).
                if let Ok(cwd) = std::env::current_dir() {
                    let map = xfade_core::analyzer::analyze(&cwd, core.db());
                    if map.lang.is_some() || map.git.is_some() {
                        eprintln!(
                            "[xfade] project: {} (lang {}, branch {})",
                            map.root,
                            map.lang.unwrap_or("?"),
                            map.git.as_ref().map(|g| g.branch.as_str()).unwrap_or("-")
                        );
                    }
                }
                let rt = tokio::runtime::Runtime::new()
                    .map_err(|e| CoreError::Proxy(format!("create tokio runtime: {e}")))?;
                rt.block_on(async {
                    let mut svc = ProxyService::new(core)
                        .with_host_port(&host, port)
                        .with_auth_token(auth_token);
                    if let Some(secs) = ttft_timeout {
                        svc.timeouts.ttft_timeout = std::time::Duration::from_secs(secs);
                    }
                    svc.serve().await
                })
            }
            Some(ServeCmd::Install {
                port,
                host,
                auth_token,
            }) => {
                let home = super::home_dir()?;
                daemon::install(&home, &host, port, auth_token, true)?;
                println!(
                    "installed daemon (label {}); logs: ~/.config/xfade/serve.log",
                    xfade_core::daemon::LABEL
                );
                Ok(())
            }
            Some(ServeCmd::Uninstall) | Some(ServeCmd::Stop) => {
                let home = super::home_dir()?;
                daemon::uninstall(&home, true)?;
                println!("uninstalled daemon");
                Ok(())
            }
            Some(ServeCmd::Restart) => {
                xfade_core::daemon::restart()?;
                println!("restarted daemon (label {})", xfade_core::daemon::LABEL);
                Ok(())
            }
            Some(ServeCmd::Status) => {
                let dd = super::data_dir()?;
                match xfade_core::daemon::read(&dd) {
                    None => {
                        println!("daemon: not installed");
                        Ok(())
                    }
                    Some(cfg) => {
                        let url = format!("http://{}:{}/__xfade/status", cfg.host, cfg.port);
                        let rt = tokio::runtime::Runtime::new()
                            .map_err(|e| CoreError::Proxy(format!("rt: {e}")))?;
                        rt.block_on(async {
                            let client = reqwest::Client::builder()
                                .redirect(reqwest::redirect::Policy::none())
                                .build()
                                .map_err(|e| CoreError::Proxy(format!("http client: {e}")))?;
                            let mut req = client.get(&url);
                            if let Some(t) = &cfg.auth_token {
                                req = req.header("Authorization", format!("Bearer {t}"));
                            }
                            match req.send().await {
                                Ok(r) if r.status().is_success() => {
                                    let v: serde_json::Value = r.json().await.unwrap_or_default();
                                    println!(
                                        "daemon: running {}:{} auth={}",
                                        cfg.host,
                                        cfg.port,
                                        cfg.auth_token.is_some()
                                    );
                                    println!("routes: {:?}", v["routes"]);
                                }
                                Ok(r) => println!("daemon: HTTP {}", r.status()),
                                Err(_) => println!(
                                    "daemon: not responding (check ~/.config/xfade/serve.log)"
                                ),
                            }
                            Ok::<(), CoreError>(())
                        })?;
                        Ok(())
                    }
                }
            }
        },
        Cmd::Proxy { cmd } => match cmd {
            ProxyCmd::Use {
                names,
                model,
                route_models,
                target,
            } => {
                if names.is_empty() {
                    return Err(CoreError::ConfigParse {
                        path: String::new(),
                        msg: "no provider names given; usage: xfade proxy use <name> [<name>...]"
                            .into(),
                    });
                }
                let core = build_core()?;
                let known: std::collections::HashSet<String> =
                    core.list(None)?.into_iter().map(|p| p.id).collect();
                for n in &names {
                    if !known.contains(n) {
                        return Err(CoreError::ProviderNotFound(format!(
                            "{n} (not in any tool; run `xfade ls` to list)"
                        )));
                    }
                }
                let route_model_map = build_route_models(&names, &route_models)?;
                let prev = core.db().get_routes().ok().flatten();
                core.db().set_routes_with_models(
                    &names,
                    model.as_deref(),
                    &target,
                    &route_model_map,
                )?;
                // Session timeline: mid-flight model switches land here
                // (`proxy use --model`), not in `xfade use` — the gateway picks
                // them up on the very next request without a client restart.
                // The handover's session_id is backfilled by the proxy from
                // the next matching request. Best-effort.
                let from = prev
                    .as_ref()
                    .and_then(|(r, m, _)| m.clone().or_else(|| r.first().cloned()));
                let to = model.clone().or_else(|| names.first().cloned());
                if from != to {
                    let _ = xfade_core::sessions::record_handover(
                        core.db(),
                        "",
                        from.as_deref(),
                        to.as_deref(),
                    );
                }
                let main = &names[0];
                let backups: Vec<&str> = names.iter().skip(1).map(|s| s.as_str()).collect();
                if backups.is_empty() {
                    println!("proxy route: {main}");
                } else {
                    println!("proxy route: {main} -> {}", backups.join(" -> "));
                }
                match model.as_deref() {
                    Some(m) => println!("model: {m}"),
                    None => println!("model: (passthrough)"),
                }
                for (id, m) in &route_model_map {
                    println!("route model: {id} = {m}");
                }
                println!("target: {target}");
                let mut masked_tools = Vec::new();
                for tool in ToolKind::ALL {
                    if let Ok(Some((tool_routes, _, _))) = core.db().get_tool_routes(tool.as_str())
                    {
                        if !tool_routes.is_empty() {
                            masked_tools.push(tool.as_str().to_string());
                        }
                    }
                }
                if !masked_tools.is_empty() {
                    println!(
                        "note: tool-specific routes are set for [{}]; they take precedence over global `proxy use` routes for those tools",
                        masked_tools.join(", ")
                    );
                }
                Ok(())
            }
            ProxyCmd::Status => {
                let core = build_core()?;
                cmd_status(&core)?;
                Ok(())
            }
            ProxyCmd::Clear => {
                let core = build_core()?;
                core.db().clear_routes()?;
                println!("routes cleared");
                Ok(())
            }
            ProxyCmd::Smart { state } => {
                let core = build_core()?;
                let on = state == "on";
                core.db().set_smart_enabled(on)?;
                if on {
                    println!("smart fader: on — light intents (error triage, tests, checks, small refactors) go local-first; heavy intents (big refactors, architecture) go cloud-first");
                } else {
                    println!("smart fader: off — static route order");
                }
                Ok(())
            }
            ProxyCmd::Failover4xx { state } => {
                let core = build_core()?;
                let on = state == "on";
                core.db().set_failover_4xx(on)?;
                if on {
                    println!("failover 4xx: on — qualifying 401/403 and model-rejection 400 responses trigger failover");
                } else {
                    println!("failover 4xx: off — only 429/5xx/transport errors trigger failover");
                }
                Ok(())
            }
            ProxyCmd::ModelsMerge { state } => {
                let core = build_core()?;
                let on = state == "on";
                core.db().set_models_merge_enabled(on)?;
                if on {
                    println!("models merge: on — /v1/models aggregates all routes; posts are pinned to the provider owning the selected model");
                } else {
                    println!("models merge: off — /v1/models is first-success passthrough");
                }
                Ok(())
            }
            ProxyCmd::HandoverInject { state } => {
                let core = build_core()?;
                let on = state == "on";
                core.db().set_handover_auto_inject_enabled(on)?;
                if on {
                    println!("handover inject: on — pending model-switch context is prepended to the next request's last user message (opt-in L3)");
                } else {
                    println!(
                        "handover inject: off — proxy does not rewrite request bodies for handover"
                    );
                }
                Ok(())
            }
            ProxyCmd::RoutingV2 { state } => {
                let core = build_core()?;
                match state.as_str() {
                    "on" => {
                        core.set_routing_v2_exec_enabled(true)?;
                        println!("routing-v2: on — matrix authoritative execution enabled");
                    }
                    "off" => {
                        core.set_routing_v2_exec_enabled(false)?;
                        println!("routing-v2: off — reverted to 0.16.1 legacy execution");
                    }
                    _ => {
                        let on = core.routing_v2_exec_enabled()?;
                        println!("routing-v2: {}", if on { "on" } else { "off" });
                    }
                }
                Ok(())
            }
        },
        Cmd::Stats { since, by } => {
            let since_ts = parse_since(&since)?;
            let group_by = match by.as_deref() {
                Some("model") => StatsGroupBy::Model,
                Some("session") => StatsGroupBy::Session,
                _ => StatsGroupBy::Provider,
            };
            let core = build_core()?;
            let rows = core.db().stats_since(&since_ts, group_by, None)?;
            if rows.is_empty() {
                println!("no requests in the last {since}");
                return Ok(());
            }
            println!(
                "{:<24} {:>10} {:>10} {:>10} {:>11} {:>12} {:>8} {:>8}",
                "group",
                "requests",
                "tokens",
                "cache_read",
                "cache_write",
                "cost (est)",
                "errors",
                "avg_ms"
            );
            for r in &rows {
                let tokens = r.prompt_tokens + r.completion_tokens;
                let cost_str = xfade_core::proxy::pricing::format_cost(r.cost_usd_micros);
                println!(
                    "{:<24} {:>10} {:>10} {:>10} {:>11} {:>12} {:>8} {:>8}",
                    r.group,
                    r.requests,
                    tokens,
                    r.cached_prompt_tokens,
                    r.cache_write_tokens,
                    cost_str,
                    r.errors,
                    r.avg_duration_ms
                );
            }
            println!("* cost estimates based on official token pricing (estimated)");
            Ok(())
        }
        Cmd::Sessions { cmd } => match cmd {
            None => {
                let core = build_core()?;
                let rows = core.db().list_sessions(50)?;
                if rows.is_empty() {
                    println!(
                        "no sessions yet (they appear once requests flow through `xfade serve`)"
                    );
                    return Ok(());
                }
                println!(
                    "{:<26} {:<8} {:<10} {:<16} {:>8} {:>12} {:<8} started",
                    "session", "tool", "provider", "model", "tokens", "cost (est)", "status"
                );
                for r in &rows {
                    let tokens = r.prompt_tokens + r.completion_tokens;
                    let cost_str = xfade_core::proxy::pricing::format_cost(r.cost_usd_micros);
                    println!(
                        "{:<26} {:<8} {:<10} {:<16} {:>8} {:>12} {:<8} {}",
                        r.id,
                        r.tool,
                        r.provider_id.as_deref().unwrap_or("-"),
                        r.model.as_deref().unwrap_or("-"),
                        tokens,
                        cost_str,
                        r.status,
                        r.started_at
                    );
                }
                Ok(())
            }
            Some(SessionsCmd::Show { id }) => {
                let core = build_core()?;
                let s = core
                    .db()
                    .get_session(&id)?
                    .ok_or_else(|| CoreError::ConfigParse {
                        path: "sessions".into(),
                        msg: format!("session '{id}' not found (see `xfade sessions`)"),
                    })?;
                println!("session:  {}", s.id);
                println!("tool:     {}", s.tool);
                println!("provider: {}", s.provider_id.as_deref().unwrap_or("-"));
                println!("model:    {}", s.model.as_deref().unwrap_or("-"));
                println!("status:   {}", s.status);
                println!("started:  {}", s.started_at);
                if let Some(e) = &s.ended_at {
                    println!("ended:    {e}");
                }
                println!(
                    "tokens:   {} prompt + {} completion",
                    s.prompt_tokens, s.completion_tokens
                );
                let cost_str = xfade_core::proxy::pricing::format_cost(s.cost_usd_micros);
                println!("cost:     {cost_str} (estimated)");
                if let Some(p) = &s.first_prompt {
                    println!("opener:   {p}");
                }
                let hs = core.db().list_handovers(&s.id)?;
                if !hs.is_empty() {
                    println!("model switches:");
                    for h in &hs {
                        let inj = if h.injected { " (injected)" } else { "" };
                        println!(
                            "  {}  {} -> {}{}",
                            h.ts,
                            h.from_model.as_deref().unwrap_or("-"),
                            h.to_model.as_deref().unwrap_or("-"),
                            inj
                        );
                    }
                }
                Ok(())
            }
        },
        Cmd::Pricing { cmd } => cmd_pricing(&build_core()?, cmd),
        Cmd::Project => {
            let core = build_core()?;
            let cwd = std::env::current_dir()?;
            let map = xfade_core::analyzer::analyze(&cwd, core.db());
            println!("root: {}", map.root);
            println!("lang: {}", map.lang.unwrap_or("(unknown)"));
            match &map.git {
                Some(g) => {
                    println!("branch: {}", g.branch);
                    println!("head: {}", g.head);
                    for s in &g.recent_subjects {
                        println!("  recent: {s}");
                    }
                }
                None => println!("git: (not a repo)"),
            }
            Ok(())
        }
        Cmd::Handover { copy, raw } => cmd_handover(copy, raw),
        Cmd::SelfUpdate => self_update(),
        Cmd::Tui { tool } => {
            let core = build_core()?;
            let tool = match tool {
                Some(t) => t,
                None => resolve_tui_tool(&core)?,
            };
            tui::run_tui(&core, tool)
        }
    }
}
