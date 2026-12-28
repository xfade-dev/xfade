use crate::args::{parse_set_value, PerSlotModels, RunOpts};
use crate::commands::{build_core, copy_to_clipboard, resolve_tool};
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use xfade_core::{
    presets::presets_for, AddProviderInput, Core, CoreError, Provider, ProviderProtocol, ToolKind,
};

/// Resolve an API key supplied via `--key`, `--key-stdin`, or `--key-env`.
///
/// Emits a warning on stderr when `--key` is used in an interactive terminal
/// so users are steered away from putting secrets in shell history or argv.
pub(crate) fn resolve_key_input(
    key: Option<String>,
    key_stdin: bool,
    key_env: Option<String>,
) -> Result<Option<String>, CoreError> {
    if key_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CoreError::ConfigParse {
                path: "stdin".into(),
                msg: format!("failed to read API key from stdin: {e}"),
            })?;
        let trimmed = buf.trim();
        if trimmed.is_empty() {
            return Err(CoreError::MissingApiKey(
                "--key-stdin received empty input".into(),
            ));
        }
        return Ok(Some(trimmed.to_string()));
    }
    if let Some(var) = key_env {
        let var = var.trim();
        if var.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "key-env".into(),
                msg: "environment variable name for --key-env cannot be empty".into(),
            });
        }
        let val = std::env::var(var).map_err(|_| {
            CoreError::MissingApiKey(format!(
                "environment variable '{var}' is not set or invalid"
            ))
        })?;
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return Err(CoreError::MissingApiKey(format!(
                "environment variable '{var}' is empty"
            )));
        }
        return Ok(Some(trimmed.to_string()));
    }
    if key.is_some() && std::io::stderr().is_terminal() {
        eprintln!(
            "warning: passing --key on the command line may expose it in shell history and process lists; prefer --key-stdin or --key-env <VAR>"
        );
    }
    Ok(key)
}

/// Interactive-mode decision: skip interactivity once NAME (positional) is provided.
/// NAME present + --base-url absent => official provider (base_url=None), no key needed;
/// NAME absent => interactive: choose a preset or custom.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_add(
    tool: Option<ToolKind>,
    name: Option<String>,
    base_url: Option<String>,
    key: Option<String>,
    protocol: Option<ProviderProtocol>,
    sets: Vec<(String, String)>,
    official: bool,
    slots: PerSlotModels,
) -> Result<(), CoreError> {
    let core = build_core()?;
    let interactive = name.is_none();

    let tool = match tool {
        Some(t) => t,
        None => {
            let items: Vec<String> = ToolKind::ALL.iter().map(|t| t.to_string()).collect();
            let idx = dialoguer::Select::new()
                .with_prompt("Select tool")
                .items(&items)
                .interact()
                .map_err(|e| CoreError::Keyring(e.to_string()))?;
            ToolKind::ALL[idx]
        }
    };

    let (name, base_url, mut extra) = match name {
        Some(n) => (n, base_url, serde_json::Value::Null),
        None => {
            let presets = presets_for(tool);
            let labels: Vec<String> = presets
                .iter()
                .map(|p| p.label.to_string())
                .chain(["Custom".into()])
                .collect();
            let idx = dialoguer::Select::new()
                .with_prompt("Select provider")
                .items(&labels)
                .interact()
                .map_err(|e| CoreError::Keyring(e.to_string()))?;
            if idx == presets.len() {
                let n = dialoguer::Input::<String>::new()
                    .with_prompt("Name")
                    .interact_text()
                    .map_err(|e| CoreError::Keyring(e.to_string()))?;
                let u = dialoguer::Input::<String>::new()
                    .with_prompt("Base URL")
                    .interact_text()
                    .map_err(|e| CoreError::Keyring(e.to_string()))?;
                (n, Some(u), serde_json::Value::Null)
            } else {
                let p = &presets[idx];
                (p.id.to_string(), p.base_url.clone(), p.extra.clone())
            }
        }
    };

    // `--official` (or an interactive pick with no URL, i.e. an official
    // preset) is explicit and must not be replaced by the global base URL.
    // Non-interactive adds with no URL fall back to the global default.
    let force_official = official || (interactive && base_url.is_none());
    let effective_base_url = core.effective_base_url(base_url.as_deref(), force_official);
    let key = if effective_base_url.is_none() {
        None
    } else {
        Some(match key {
            Some(k) => k,
            // Non-interactive: fall back to the global API key when --key is omitted.
            None if !interactive && core.global_api_key().is_some() => {
                core.global_api_key().unwrap_or_default()
            }
            None => dialoguer::Password::new()
                .with_prompt("API Key")
                .interact()
                .map_err(|e| CoreError::Keyring(e.to_string()))?,
        })
    };

    let mut map = extra.as_object().cloned().unwrap_or_default();
    for (k, v) in sets {
        map.insert(k, parse_set_value(&v));
    }
    // Explicit per-slot flags win over a `--set` of the same key.
    for (k, v) in slots.entries(tool)? {
        map.insert(k, v);
    }
    if !map.is_empty() {
        extra = serde_json::Value::Object(map);
    }

    let p = core.add_provider_from_input(AddProviderInput {
        id: name.clone(),
        tool,
        base_url,
        api_key: key,
        protocol,
        extra,
        official: force_official,
        // `xfade add` has always upserted; keep that for scripts.
        overwrite: true,
    })?;
    let official = p.is_official();
    println!("added {tool}/{}", p.id);
    if !official {
        println!("run `xfade use {} --tool {tool}` to switch", p.id);
    }
    Ok(())
}

/// `xfade run <name> [--tool t] [-- <args>]`: exec the tool's binary with the
/// provider injected — env for claude/aider, `-c` overrides for codex, an
/// inline `OPENCODE_CONFIG_CONTENT` for opencode; on-disk configs stay
/// untouched. Official providers launch the tool as-is (no injection).
/// Tools without a verified injection contract get a `xfade use` hint.
fn prepare_profile_gateway(
    core: &Core,
    tool: ToolKind,
    p: &xfade_core::models::Provider,
    profile_name: &str,
) -> Result<(xfade_core::models::Provider, String), CoreError> {
    let trimmed = profile_name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::ConfigParse {
            path: "model_map_profile".into(),
            msg: "profile name cannot be empty".into(),
        });
    }
    if core.db().get_model_map_profile(trimmed)?.is_none() {
        return Err(CoreError::ConfigParse {
            path: "model_map_profile".into(),
            msg: format!("profile '{trimmed}' not found"),
        });
    }
    let port = xfade_core::daemon::read(core.data_dir())
        .map(|cfg| cfg.port)
        .unwrap_or(24860);
    xfade_core::daemon_spawner::ensure_gateway_running(core.data_dir(), port)?;
    let tm = xfade_core::store::tokens::TokenManager::new(std::sync::Arc::new(core.db().clone()));
    let scoped_token = tm.create_profile_token(tool, trimmed)?;
    let mut gw_p = p.clone();
    gw_p.base_url = Some(format!("http://127.0.0.1:{port}"));
    Ok((gw_p, scoped_token))
}

pub(crate) fn cmd_run(
    name: &str,
    tool: Option<ToolKind>,
    profile: Option<&str>,
    args: &[String],
) -> Result<(), CoreError> {
    use std::process::Command;

    let core = build_core()?;
    let tool = resolve_tool(&core, name, tool)?;
    let p = core
        .list(Some(tool))?
        .into_iter()
        .find(|p| p.id == name)
        .ok_or_else(|| CoreError::ProviderNotFound(name.into()))?;
    let p = core.enrich_model_metadata(p)?;

    let env_profile = std::env::var("XFADE_PROFILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_profile = profile.or(env_profile.as_deref());
    let (launch_p, key, scrub_upstream_env) = if let Some(prof) = effective_profile {
        if p.is_official() {
            return Err(CoreError::ConfigParse {
                path: "run".into(),
                msg: "--profile cannot be used with official providers".into(),
            });
        }
        let (gw_p, tok) = prepare_profile_gateway(&core, tool, &p, prof)?;
        (gw_p, Some(tok), true)
    } else if p.is_official() {
        (p, None, false)
    } else {
        let k = core.secrets().get(&p.key_ref)?;
        (p, Some(k), false)
    };
    let plan = xfade_core::launch::launch_plan(&launch_p, key.as_deref())?;
    warn_legacy_wire_api(tool);
    warm_project_map(&core);

    let bin = xfade_core::run::resolve_command(xfade_core::run::tool_command(tool));
    let mut cmd = Command::new(&bin);
    cmd.args(plan.args_prefix()).args(args);
    if scrub_upstream_env {
        for var in UPSTREAM_CREDENTIAL_ENVS {
            cmd.env_remove(var);
        }
    }
    let status = cmd.envs(plan.env().to_vec()).status().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("'{bin}' not found in PATH; is {} installed?", tool.label()),
            ))
        } else {
            e.into()
        }
    })?;
    std::process::exit(status.code().unwrap_or(1));
}

/// Cache the launch directory's project fingerprint so handover context
/// (L3) resolves to the project the tool was started in, not the daemon's cwd.
/// Directories without language/git signals are skipped by `analyze`.
pub(crate) fn warm_project_map(core: &Core) {
    if let Ok(cwd) = std::env::current_dir() {
        let _ = xfade_core::analyzer::analyze(&cwd, core.db());
    }
}

/// Newer Codex refuses to start when any ~/.codex/config.toml provider still
/// uses wire_api="chat" (whole-file validation) — warn even though our own
/// injection never writes that value.
pub(crate) fn warn_legacy_wire_api(tool: ToolKind) {
    if tool != ToolKind::Codex {
        return;
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if let Some(w) = xfade_core::launch::codex_legacy_wire_api_warning(&home) {
            eprintln!("[xfade] warning: {w}");
        }
    }
}

/// `xfade <tool> [name] [--model m] ...`: instant-launch flavor of `run` —
/// the tool name is the subcommand, provider/model/key are resolved on the
/// spot (auto-created from a preset or `--base-url` when unregistered) and
/// the tool's on-disk config is never touched. Injection covers claude /
/// aider (env), codex (`-c` overrides + env key), opencode (inline
/// `OPENCODE_CONFIG_CONTENT`), and agy (inline `--settings` + `GEMINI_*` env)
/// — other tools get a `xfade use` hint.
pub(crate) fn cmd_run_instant(tool: ToolKind, opts: RunOpts) -> Result<(), CoreError> {
    use std::process::Command;

    if !matches!(
        tool,
        ToolKind::ClaudeCode
            | ToolKind::Aider
            | ToolKind::Codex
            | ToolKind::OpenCode
            | ToolKind::Agy
    ) {
        return Err(CoreError::ConfigParse {
            path: "run".into(),
            msg: format!(
                "instant launch doesn't support {} (config-file driven; use `xfade use` instead)",
                tool.label()
            ),
        });
    }
    let env_profile = std::env::var("XFADE_PROFILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_profile = opts.profile.as_deref().or(env_profile.as_deref());
    if effective_profile.is_some() {
        if opts.direct {
            return Err(CoreError::ConfigParse {
                path: "run".into(),
                msg: "--profile requires gateway mode (cannot be combined with --direct)".into(),
            });
        }
        if opts.base_url.is_some() || opts.key.is_some() || opts.key_stdin || opts.key_env.is_some()
        {
            return Err(CoreError::ConfigParse {
                path: "run".into(),
                msg: "--profile routes through the shared local gateway using stored provider credentials; cannot be combined with --base-url, --key, --key-stdin, or --key-env".into(),
            });
        }
    }
    let resolved_key = resolve_key_input(opts.key.clone(), opts.key_stdin, opts.key_env.clone())?;
    let core = build_core()?;
    let mut p = resolve_instant_provider(&core, tool, &opts, resolved_key.as_deref())?;

    // One-off overrides on the clone: never persisted, never written to the
    // tool's own config.
    if let Some(m) = &opts.model {
        let mut map = p.extra.as_object().cloned().unwrap_or_default();
        map.insert("model".to_string(), serde_json::Value::String(m.clone()));
        p.extra = serde_json::Value::Object(map);
    }
    if let Some(u) = &opts.base_url {
        p.base_url = Some(u.clone());
    }
    let p = core.enrich_model_metadata(p)?;

    // Key precedence: CLI key (--key/--key-stdin/--key-env) > the provider's
    // stored secret > the global key. A --base-url override that flips an
    // official provider to third-party requires a key.
    let key = match &resolved_key {
        Some(k) => Some(k.clone()),
        None if p.is_official() => None,
        None => core
            .secrets()
            .get(&p.key_ref)
            .ok()
            .or_else(|| core.global_api_key()),
    };
    if !p.is_official() && key.is_none() {
        return Err(CoreError::MissingApiKey(format!(
            "provider '{}/{}' has no API key; pass --key-stdin, --key-env <VAR>, or set a global key (`xfade config set api_key <key>`)",
            tool, p.id
        )));
    }

    warn_legacy_wire_api(tool);
    warm_project_map(&core);

    let mut tool_args = opts.args.clone();
    if opts.handover {
        let cwd = std::env::current_dir()?;
        let brief = xfade_core::sessions::handover::collect_handover(
            core.db(),
            &cwd,
            xfade_core::sessions::handover::DEFAULT_MAX_DIFF_CHARS,
        );
        let md = brief.to_markdown();
        let injection = brief.to_injection_xml(None, None);
        let copied = copy_to_clipboard(&md).is_ok();
        eprintln!("╭────────────────────── [xfade] Session Handover ──────────────────────╮");
        if copied {
            eprintln!("│ Context from previous session captured & copied to clipboard!        │");
        } else {
            eprintln!("│ Context from previous session captured successfully.                 │");
        }
        eprintln!("╰──────────────────────────────────────────────────────────────────────╯");

        match tool {
            ToolKind::ClaudeCode | ToolKind::Codex | ToolKind::OpenCode => {
                if tool_args.is_empty() {
                    tool_args.push(injection);
                } else {
                    let first = &mut tool_args[0];
                    *first = format!("{injection}\n\n{first}");
                }
            }
            ToolKind::Aider if !tool_args.iter().any(|a| a == "--message" || a == "-m") => {
                tool_args.insert(0, injection);
                tool_args.insert(0, "--message".into());
            }
            _ => {}
        }
    }

    let use_gateway = !opts.direct && !p.is_official();
    let exit_code = if let Some(prof) = effective_profile {
        if p.is_official() {
            return Err(CoreError::ConfigParse {
                path: "run".into(),
                msg: "--profile cannot be used with official providers".into(),
            });
        }
        let (gw_p, scoped_token) = prepare_profile_gateway(&core, tool, &p, prof)?;
        let plan = xfade_core::launch::launch_plan(&gw_p, Some(&scoped_token))?;
        let bin = xfade_core::run::resolve_command(xfade_core::run::tool_command(tool));
        let mut cmd = Command::new(&bin);
        cmd.args(plan.args_prefix()).args(&tool_args);
        for var in UPSTREAM_CREDENTIAL_ENVS {
            cmd.env_remove(var);
        }
        let status = cmd.envs(plan.env().to_vec()).status().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("'{bin}' not found in PATH; is {} installed?", tool.label()),
                ))
            } else {
                e.into()
            }
        })?;
        status.code().unwrap_or(1)
    } else if use_gateway {
        if let (Some(_), Some(url)) = (&opts.base_url, p.base_url.as_deref()) {
            if !matches!(core.is_domain_allowed(url), Ok(true)) {
                let domain = xfade_core::store::db::normalize_domain(url);
                eprintln!(
                    "[xfade] warning: --base-url domain '{domain}' is not in the egress whitelist; \
                     gateway requests will be blocked with 403 (run `xfade egress add {domain}` or pass `--direct`)"
                );
            }
        }
        run_instant_via_temp_gateway(&core, tool, &p, key.as_deref(), &tool_args)?
    } else {
        let plan = xfade_core::launch::launch_plan(&p, key.as_deref())?;
        let bin = xfade_core::run::resolve_command(xfade_core::run::tool_command(tool));
        let status = Command::new(&bin)
            .args(plan.args_prefix())
            .args(&tool_args)
            .envs(plan.env().to_vec())
            .status()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    CoreError::Io(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("'{bin}' not found in PATH; is {} installed?", tool.label()),
                    ))
                } else {
                    e.into()
                }
            })?;
        status.code().unwrap_or(1)
    };
    std::process::exit(exit_code);
}

/// Known upstream credential env vars that must not leak into the child when
/// launching through the temp gateway (parent process may still hold them).
const UPSTREAM_CREDENTIAL_ENVS: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "OPENAI_API_KEY_CODEX",
    xfade_core::launch::CODEX_KEY_ENV,
    "AIDER_OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "XAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "MOONSHOT_API_KEY",
];

fn run_instant_via_temp_gateway(
    core: &Core,
    tool: ToolKind,
    upstream: &Provider,
    key: Option<&str>,
    tool_args: &[String],
) -> Result<i32, CoreError> {
    use std::process::Command;
    use xfade_core::proxy::ProxyService;

    let rt = tokio::runtime::Runtime::new().map_err(|e| CoreError::Proxy(format!("rt: {e}")))?;

    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .map_err(|e| CoreError::Proxy(format!("bind temp gateway: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| CoreError::Proxy(format!("temp gateway addr: {e}")))?
        .port();

    let mut svc = ProxyService::new(core.clone())
        .with_host_port("127.0.0.1", port)
        .with_require_client_token(true)
        .with_instant_route(upstream.clone())
        .with_drain_budget(std::time::Duration::from_secs(5));
    if let Some(k) = key {
        svc = svc.with_secret_override(&upstream.key_ref, k);
    }

    let local_token = svc
        .token_manager
        .get_or_create(tool)
        .map_err(|e| CoreError::Proxy(format!("temp gateway token: {e}")))?;

    let mut gateway_provider = upstream.clone();
    gateway_provider.base_url = Some(format!("http://127.0.0.1:{port}"));
    let plan = xfade_core::launch::launch_plan(&gateway_provider, Some(local_token.as_str()))?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let serve_handle = rt.spawn(async move {
        svc.serve_with_listener_and_shutdown(listener, async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Brief readiness wait so the child does not race an unbound listener.
    std::thread::sleep(std::time::Duration::from_millis(50));

    let bin = xfade_core::run::resolve_command(xfade_core::run::tool_command(tool));
    let mut cmd = Command::new(&bin);
    cmd.args(plan.args_prefix()).args(tool_args);
    for name in UPSTREAM_CREDENTIAL_ENVS {
        cmd.env_remove(name);
    }
    for (k, v) in plan.env() {
        cmd.env(k, v);
    }
    let status = cmd.status();

    let _ = shutdown_tx.send(());
    let _ = rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), serve_handle).await
    });

    match status {
        Ok(s) => Ok(s.code().unwrap_or(1)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("'{bin}' not found in PATH; is {} installed?", tool.label()),
            )))
        }
        Err(e) => Err(e.into()),
    }
}

/// Resolve the provider for an instant launch. Order:
/// 1. NAME given → registered provider, else preset (auto-created; third-party
///    presets may use the global key, unlike `use`), else `--base-url` ad-hoc
///    creation, else not-found.
/// 2. NAME omitted, `--model` given → reverse lookup over registered
///    providers + presets (id or extra.model, case-insensitive prefix);
///    exactly one hit adopts it, zero/ambiguous error out.
/// 3. Both omitted → the tool's active provider, else a bare official launch.
pub(crate) fn resolve_instant_provider(
    core: &Core,
    tool: ToolKind,
    opts: &RunOpts,
    resolved_key: Option<&str>,
) -> Result<Provider, CoreError> {
    let registered = core.list(Some(tool))?;
    let name = match &opts.name {
        Some(n) => n.clone(),
        None => match &opts.model {
            None => {
                return Ok(core
                    .current(tool)?
                    .unwrap_or_else(|| Provider::new("official", tool, None)));
            }
            Some(m) => match reverse_lookup(&registered, tool, m)? {
                Some(n) => n,
                None => {
                    return Err(CoreError::ProviderNotFound(format!(
                        "no provider or preset matches model '{m}'; pass a name or --base-url"
                    )));
                }
            },
        },
    };

    if let Some(p) = registered.iter().find(|p| p.id == name) {
        return Ok(p.clone());
    }
    if let Some(preset) = presets_for(tool).into_iter().find(|p| p.id == name) {
        let is_local_proxy = name == "local-proxy";
        let preset_official = preset.is_official();
        let mut p = Provider::new(&name, tool, preset.base_url);
        p.extra = preset.extra;
        // Key: official needs none; local-proxy uses the fixed proxy token;
        // third-party: --key or the global key. Unlike `use` (which refuses to
        // auto-create third-party presets — a placeholder written into the
        // tool config breaks its auth), a launch never writes the tool config,
        // so a bad key just fails this one request.
        let key = if preset_official {
            None
        } else if is_local_proxy {
            Some("xfade-local-proxy".to_string())
        } else {
            resolved_key
                .map(str::to_string)
                .or_else(|| core.global_api_key())
        };
        if !p.is_official() && key.is_none() {
            return Err(CoreError::MissingApiKey(format!(
                "'{name}' is a third-party preset and needs an API key: pass --key-stdin, \
                 --key-env <VAR>, set a global key (`xfade config set api_key <key>`), or add it first \
                 (`xfade add {name} --tool {tool} --base-url <url> --key-stdin`)"
            )));
        }
        core.add_provider(p.clone(), key.as_deref())?;
        println!("auto-created {tool}/{name} from preset");
        return Ok(p);
    }
    if let Some(url) = &opts.base_url {
        let key = resolved_key
            .map(str::to_string)
            .or_else(|| core.global_api_key());
        if key.is_none() {
            return Err(CoreError::MissingApiKey(format!(
                "creating '{name}' with --base-url needs an API key: pass --key-stdin, --key-env <VAR>, or set a global key"
            )));
        }
        let p = Provider::new(&name, tool, Some(url.clone()));
        core.add_provider(p.clone(), key.as_deref())?;
        println!("auto-created {tool}/{name}");
        return Ok(p);
    }
    Err(CoreError::ProviderNotFound(format!(
        "{name} (run `xfade ls` / `xfade presets` to list, or create ad hoc with --base-url)"
    )))
}

/// Reverse lookup for `xfade <tool> --model <m>` without a name: candidates are
/// registered providers and presets whose `id` or `extra.model` equals or
/// (case-insensitively) prefixes the model. Exactly one candidate adopts it.
pub(crate) fn reverse_lookup(
    registered: &[Provider],
    tool: ToolKind,
    model: &str,
) -> Result<Option<String>, CoreError> {
    let m = model.to_ascii_lowercase();
    let mut hits: Vec<String> = Vec::new();
    for p in registered {
        if model_hit(&p.id, p.extra.get("model").and_then(|v| v.as_str()), &m)
            && !hits.contains(&p.id)
        {
            hits.push(p.id.clone());
        }
    }
    for preset in presets_for(tool) {
        if !hits.contains(&preset.id)
            && model_hit(
                &preset.id,
                preset.extra.get("model").and_then(|v| v.as_str()),
                &m,
            )
        {
            hits.push(preset.id.clone());
        }
    }
    match hits.len() {
        0 => Ok(None),
        1 => Ok(Some(hits.remove(0))),
        _ => Err(CoreError::ConfigParse {
            path: String::new(),
            msg: format!("model '{model}' is ambiguous between {hits:?}; pass an explicit name"),
        }),
    }
}

pub(crate) fn model_hit(id: &str, extra_model: Option<&str>, lower_model: &str) -> bool {
    let id = id.to_ascii_lowercase();
    if id == lower_model || lower_model.starts_with(&id) {
        return true;
    }
    match extra_model {
        Some(em) => {
            let em = em.to_ascii_lowercase();
            em == lower_model || lower_model.starts_with(&em)
        }
        None => false,
    }
}
