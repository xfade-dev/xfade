use crate::dto::{
    AddProviderInput, ConfigDto, ConfigInput, ModelCandidateDto, ModelCandidateSource, ModelMapDto,
    ModelMapProfileDto, ModelMapTemplateDto, ModelMappingDto, PresetDto, ProxyFlagsDto,
    ProxyFlagsInput, ProxyStatus, RoutesDto, TemplatePreviewDto, TemplateSyncDto, ToolTabsDto,
    UpdateProviderInput,
};
use crate::state::AppState;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;
use tauri::State;
use xfade_core::models::{Provider, ProviderProtocol, ToolKind};
use xfade_core::presets::presets_for;
use xfade_core::security::doctor::SecurityDoctorReport;
use xfade_core::service::{probe_latency, probe_models_http, probe_target};
use xfade_core::store::db::{RequestLog, StatsGroupBy, StatsRow};
use xfade_core::Core;

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Mask a secret key for display using char-safe boundaries (`••••` for `< 12` chars,
/// otherwise `first3…last4`).
fn mask_key(k: &str) -> String {
    let chars: Vec<char> = k.chars().collect();
    if chars.len() < 12 {
        return "••••".to_string();
    }
    let prefix: String = chars[..3].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{suffix}")
}

// ----- provider management -----

#[tauri::command]
pub async fn list_providers(
    state: State<'_, AppState>,
    tool: Option<ToolKind>,
) -> CmdResult<Vec<Provider>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.list(tool))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn add_provider(state: State<'_, AppState>, input: AddProviderInput) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let requested = input
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty());
        if !input.official && requested.is_none() && core.effective_base_url(None, false).is_none()
        {
            return Err(xfade_core::CoreError::ConfigParse {
                path: "base_url".into(),
                msg: "Base URL required (set global default in Settings or enable Official)".into(),
            });
        }
        let extra = if input.extra.is_null() {
            serde_json::Value::Null
        } else {
            input.extra
        };
        core.add_provider_from_input(xfade_core::AddProviderInput {
            id: input.id.trim().to_string(),
            tool: input.tool,
            base_url: requested.map(|u| u.to_string()),
            api_key: input.key,
            protocol: input.protocol,
            extra,
            official: input.official,
            overwrite: false,
        })
        .map(|_| ())
    })
    .await
    .map_err(err)?
    .map_err(err)
}

fn update_provider_core(
    core: &Core,
    input: UpdateProviderInput,
) -> Result<(), xfade_core::CoreError> {
    let mut p = core
        .list(Some(input.tool))?
        .into_iter()
        .find(|p| p.id == input.id)
        .ok_or_else(|| {
            xfade_core::CoreError::ProviderNotFound(format!("{}/{}", input.tool, input.id))
        })?;
    p.base_url = input.base_url;
    p.protocol = match input.protocol {
        Some(proto) => proto,
        None => Provider::new(&p.id, p.tool, p.base_url.clone()).protocol,
    };
    p.extra = input.extra;
    core.update_provider_and_reapply(&p, input.key.as_deref())?;
    Ok(())
}

#[tauri::command]
pub async fn update_provider(
    state: State<'_, AppState>,
    input: UpdateProviderInput,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || update_provider_core(&core, input))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn remove_provider(
    state: State<'_, AppState>,
    tool: ToolKind,
    id: String,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.remove(tool, &id))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn use_provider(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tool: ToolKind,
    id: String,
    direct: Option<bool>,
) -> CmdResult<()> {
    let core = state.core.clone();
    let direct = direct.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || core.use_provider(tool, &id, direct))
        .await
        .map_err(err)?
        .map_err(err)?;
    crate::tray::trigger_refresh(&app);
    Ok(())
}

#[tauri::command]
pub async fn is_tool_direct(state: State<'_, AppState>, tool: ToolKind) -> CmdResult<bool> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.is_direct(tool))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn current_provider(
    state: State<'_, AppState>,
    tool: ToolKind,
) -> CmdResult<Option<Provider>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.current(tool))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn list_presets(tool: ToolKind) -> CmdResult<Vec<PresetDto>> {
    Ok(presets_for(tool).into_iter().map(PresetDto::from).collect())
}

#[tauri::command]
pub async fn import_provider(
    state: State<'_, AppState>,
    tool: ToolKind,
) -> CmdResult<Option<Provider>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.import(tool))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn list_backups(state: State<'_, AppState>, tool: ToolKind) -> CmdResult<Vec<String>> {
    let core = state.core.clone();
    let paths = tauri::async_runtime::spawn_blocking(move || core.backups(tool))
        .await
        .map_err(err)?
        .map_err(err)?;
    Ok(paths.into_iter().map(|p| p.display().to_string()).collect())
}

#[tauri::command]
pub async fn restore_backup(
    state: State<'_, AppState>,
    tool: ToolKind,
    path: String,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.restore_backup(tool, std::path::Path::new(&path))
    })
    .await
    .map_err(err)?
    .map_err(err)
}

// ----- global config -----

fn get_config_core(core: &Core) -> ConfigDto {
    let cfg = core.config();
    let api_key = core.global_api_key();
    ConfigDto {
        secrets: cfg.secrets.to_string(),
        base_url: cfg.base_url,
        model: cfg.model,
        api: cfg.api,
        api_key: api_key.as_ref().map(|k| mask_key(k)),
        keychain_allow_all: cfg.keychain_allow_all,
        require_client_token: cfg.require_client_token,
        ttft_timeout_secs: cfg.ttft_timeout_secs,
        idle_timeout_secs: cfg.idle_timeout_secs,
    }
}

fn set_config_core(core: &Core, input: ConfigInput) -> Result<ConfigDto, xfade_core::CoreError> {
    core.update_config(
        input.secrets.as_deref(),
        input.base_url.as_deref(),
        input.model.as_deref(),
        input.api.as_deref(),
    )?;
    if let Some(allow) = input.keychain_allow_all {
        core.set_keychain_allow_all(allow)?;
    }
    if let Some(req_tok) = input.require_client_token {
        core.set_require_client_token(req_tok)?;
    }
    if let Some(ttft) = input.ttft_timeout_secs {
        core.set_ttft_timeout_secs(ttft)?;
    }
    if let Some(idle) = input.idle_timeout_secs {
        core.set_idle_timeout_secs(idle)?;
    }
    if let Some(k) = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        core.set_global_api_key(k)?;
    }
    Ok(get_config_core(core))
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> CmdResult<ConfigDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || get_config_core(&core))
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn set_config(state: State<'_, AppState>, input: ConfigInput) -> CmdResult<ConfigDto> {
    let core = state.core.clone();
    let res: Result<ConfigDto, xfade_core::CoreError> =
        tauri::async_runtime::spawn_blocking(move || set_config_core(&core, input))
            .await
            .map_err(err)?;
    res.map_err(err)
}

fn get_tool_tabs_core(core: &Core) -> Result<ToolTabsDto, xfade_core::CoreError> {
    let cfg = core.config();
    Ok(ToolTabsDto {
        visible_tools: cfg.visible_tools,
        resolved_visible_tools: core.visible_tools()?,
        default_tool: core.default_tool()?,
    })
}

fn set_tool_tabs_core(
    core: &Core,
    visible_tools: Option<Vec<ToolKind>>,
) -> Result<ToolTabsDto, xfade_core::CoreError> {
    match visible_tools {
        Some(tools) => core.update_visible_tools(&tools)?,
        None => core.reset_visible_tools()?,
    }
    get_tool_tabs_core(core)
}

#[tauri::command]
pub async fn get_tool_tabs(state: State<'_, AppState>) -> CmdResult<ToolTabsDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || get_tool_tabs_core(&core))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn set_tool_tabs(
    state: State<'_, AppState>,
    visible_tools: Option<Vec<ToolKind>>,
) -> CmdResult<ToolTabsDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || set_tool_tabs_core(&core, visible_tools))
        .await
        .map_err(err)?
        .map_err(err)
}

// ----- proxy runtime switches (SQLite proxy_state) -----

fn get_proxy_flags_core(core: &Core) -> Result<ProxyFlagsDto, xfade_core::CoreError> {
    let db = core.db();
    Ok(ProxyFlagsDto {
        smart_enabled: db.smart_enabled()?,
        failover_4xx: db.get_failover_4xx()?,
        handover_auto_inject: db.handover_auto_inject_enabled()?,
        routing_v2_exec: core.routing_v2_exec_enabled()?,
    })
}

fn set_proxy_flags_core(
    core: &Core,
    input: ProxyFlagsInput,
) -> Result<ProxyFlagsDto, xfade_core::CoreError> {
    let db = core.db();
    if let Some(on) = input.smart_enabled {
        db.set_smart_enabled(on)?;
    }
    if let Some(on) = input.failover_4xx {
        db.set_failover_4xx(on)?;
    }
    if let Some(on) = input.handover_auto_inject {
        db.set_handover_auto_inject_enabled(on)?;
    }
    if let Some(on) = input.routing_v2_exec {
        core.set_routing_v2_exec_enabled(on)?;
    }
    get_proxy_flags_core(core)
}

#[tauri::command]
pub async fn get_proxy_flags(state: State<'_, AppState>) -> CmdResult<ProxyFlagsDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || get_proxy_flags_core(&core))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn set_proxy_flags(
    state: State<'_, AppState>,
    input: ProxyFlagsInput,
) -> CmdResult<ProxyFlagsDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || set_proxy_flags_core(&core, input))
        .await
        .map_err(err)?
        .map_err(err)
}

// ----- proxy / routes / stats / logs -----

/// Give the freshly started daemon a short window to report running, so the
/// UI does not flash "stopped" immediately after a start or restart.
async fn wait_until_running(app: &tauri::AppHandle) -> ProxyStatus {
    for _ in 0..8 {
        let status = crate::daemon_ctl::status_from_config().await;
        if status.running {
            crate::tray::trigger_refresh(app);
            return status;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    crate::tray::trigger_refresh(app);
    crate::daemon_ctl::status_from_config().await
}

#[tauri::command]
pub async fn proxy_start(
    app: tauri::AppHandle,
    host: String,
    port: u16,
    auth_token: Option<String>,
) -> CmdResult<ProxyStatus> {
    // Run `xfade serve install` via the sidecar (the GUI self-installs the daemon, no CLI pre-install needed).
    crate::daemon_ctl::start(&app, host, port, auth_token).await?;
    Ok(wait_until_running(&app).await)
}

#[tauri::command]
pub async fn proxy_stop(app: tauri::AppHandle) -> CmdResult<ProxyStatus> {
    crate::daemon_ctl::stop().await?;
    crate::tray::trigger_refresh(&app);
    Ok(crate::daemon_ctl::status_from_config().await)
}

#[tauri::command]
pub async fn proxy_restart(app: tauri::AppHandle) -> CmdResult<ProxyStatus> {
    crate::daemon_ctl::restart(&app).await?;
    Ok(wait_until_running(&app).await)
}

#[tauri::command]
pub async fn proxy_status() -> CmdResult<ProxyStatus> {
    Ok(crate::daemon_ctl::status_from_config().await)
}

#[tauri::command]
pub async fn get_routes(state: State<'_, AppState>) -> CmdResult<Option<RoutesDto>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let r = core.db().get_routes()?;
        let route_models = core.db().get_route_models()?;
        Ok::<_, xfade_core::CoreError>(r.map(|(routes, model_override, target_protocol)| {
            RoutesDto {
                routes,
                model_override,
                target_protocol,
                route_models,
            }
        }))
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn set_routes(
    state: State<'_, AppState>,
    routes: Vec<String>,
    model_override: Option<String>,
    target_protocol: String,
    route_models: Option<BTreeMap<String, String>>,
) -> CmdResult<()> {
    let core = state.core.clone();
    let models = route_models.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        core.db().set_routes_with_models(
            &routes,
            model_override.as_deref(),
            &target_protocol,
            &models,
        )
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn get_tool_routes(
    state: State<'_, AppState>,
    tool: String,
) -> CmdResult<Option<RoutesDto>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let r = core.get_tool_routes(&tool)?;
        let route_models = core.db().get_route_models()?;
        Ok::<_, xfade_core::CoreError>(r.map(|(routes, model_override, target_protocol)| {
            RoutesDto {
                routes,
                model_override,
                target_protocol,
                route_models,
            }
        }))
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn set_tool_routes(
    state: State<'_, AppState>,
    tool: String,
    routes: Vec<String>,
    model_override: Option<String>,
    target_protocol: String,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.set_tool_routes(&tool, &routes, model_override.as_deref(), &target_protocol)
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn clear_routes(state: State<'_, AppState>) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().clear_routes())
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn stats(
    state: State<'_, AppState>,
    since: String,
    by: StatsGroupBy,
) -> CmdResult<Vec<StatsRow>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().stats_since(&since, by, None))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn recent_logs(state: State<'_, AppState>, limit: usize) -> CmdResult<Vec<RequestLog>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().recent_request_logs(limit))
        .await
        .map_err(err)?
        .map_err(err)
}

// ----- probing, model map & security doctor -----

#[tauri::command]
pub async fn probe_provider_latency(
    state: State<'_, AppState>,
    tool: ToolKind,
    id: String,
) -> CmdResult<Option<u128>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let p = core
            .list(Some(tool))
            .map_err(err)?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("provider not found: {tool}/{id}"))?;
        let Some(base_url) = core.effective_base_url(p.base_url.as_deref(), p.is_official()) else {
            return Ok(None);
        };
        let Some((host, port)) = probe_target(&base_url) else {
            return Ok(None);
        };
        Ok(probe_latency(&host, port, Duration::from_secs(3)))
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn probe_provider_models(
    state: State<'_, AppState>,
    tool: ToolKind,
    id: String,
    base_url: Option<String>,
    api_key: Option<String>,
    protocol: Option<ProviderProtocol>,
) -> CmdResult<Vec<String>> {
    let core = state.core.clone();
    let key_override = api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let url_override = base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let (resolved_url, resolved_proto, stored_key) =
        tauri::async_runtime::spawn_blocking(move || {
            let mut p = core
                .list(Some(tool))
                .map_err(err)?
                .into_iter()
                .find(|p| p.id == id)
                .ok_or_else(|| format!("provider not found: {tool}/{id}"))?;
            if let Some(u) = url_override {
                p.base_url = Some(u);
            }
            if let Some(proto) = protocol {
                p.protocol = proto;
            }
            core.resolve_probe_params(&p).map_err(err)
        })
        .await
        .map_err(err)??;
    let effective_key = key_override.or(stored_key);
    probe_models_http(
        &resolved_url,
        resolved_proto,
        effective_key.as_deref(),
        Duration::from_secs(5),
    )
    .await
}

#[tauri::command]
pub async fn probe_models_adhoc(
    base_url: String,
    api_key: Option<String>,
    protocol: Option<ProviderProtocol>,
) -> CmdResult<Vec<String>> {
    let proto = protocol.unwrap_or(ProviderProtocol::Chat);
    probe_models_http(
        base_url.trim(),
        proto,
        api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        Duration::from_secs(5),
    )
    .await
}

#[tauri::command]
pub async fn get_model_map(state: State<'_, AppState>) -> CmdResult<ModelMapDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let raw = core.db().get_model_mappings().map_err(err)?;
        let models_merge = core.db().models_merge_enabled().map_err(err)?;
        let mut mappings = Vec::new();
        for (alias, pairs) in raw {
            for (provider_id, upstream_model) in pairs {
                mappings.push(ModelMappingDto {
                    alias: alias.clone(),
                    provider_id,
                    upstream_model,
                });
            }
        }
        Ok(ModelMapDto {
            mappings,
            models_merge,
        })
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn set_model_mapping(
    state: State<'_, AppState>,
    alias: String,
    provider_id: String,
    upstream_model: String,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.db()
            .set_model_mapping(&alias, &provider_id, &upstream_model)
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn remove_model_mapping(
    state: State<'_, AppState>,
    alias: String,
    provider_id: Option<String>,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.db()
            .remove_model_mapping(&alias, provider_id.as_deref())
            .map(|_| ())
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn set_models_merge(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().set_models_merge_enabled(enabled))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn list_model_map_templates() -> CmdResult<Vec<ModelMapTemplateDto>> {
    tauri::async_runtime::spawn_blocking(|| {
        xfade_core::model_map_templates::all_templates()
            .into_iter()
            .map(|t| ModelMapTemplateDto {
                id: t.id,
                name: t.name,
                description: t.description,
                client_tool: t.client_tool,
                rule_count: t.rules.len(),
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(err)
}

#[tauri::command]
pub async fn sync_model_map_templates(
    state: State<'_, AppState>,
    url: Option<String>,
    dry_run: Option<bool>,
) -> CmdResult<TemplateSyncDto> {
    let core = state.core.clone();
    let target = url
        .as_deref()
        .unwrap_or(xfade_core::proxy::DEFAULT_OPENROUTER_MODELS_URL)
        .to_string();
    let allowed = tauri::async_runtime::spawn_blocking(move || core.is_domain_allowed(&target))
        .await
        .map_err(err)?
        .unwrap_or(false);
    if !allowed {
        let blocked_url = url
            .as_deref()
            .unwrap_or(xfade_core::proxy::DEFAULT_OPENROUTER_MODELS_URL);
        return Err(format!(
            "blocked by egress policy: {blocked_url} is not in the registered domain allowlist"
        ));
    }
    let res = xfade_core::model_map_templates::sync_model_map_templates(
        url.as_deref(),
        dry_run.unwrap_or(false),
    )
    .await
    .map_err(err)?;
    Ok(TemplateSyncDto {
        source_url: res.source_url,
        source_kind: res.source_kind,
        templates_updated: res.templates_updated,
        models_inspected: res.models_inspected,
        output_path: res.output_path,
    })
}

#[tauri::command]
pub async fn preview_model_map_template(
    state: State<'_, AppState>,
    template_id: String,
    provider_id: String,
    probe: Option<bool>,
) -> CmdResult<TemplatePreviewDto> {
    let provider_id = provider_id.trim().to_string();
    let should_probe = probe.unwrap_or(true) && provider_id != "*";

    let core = state.core.clone();
    let pid_lookup = provider_id.clone();
    let (tpl, target_provider, probe_params) = tauri::async_runtime::spawn_blocking(move || {
        let tpl = xfade_core::model_map_templates::find_template(&template_id)
            .ok_or_else(|| format!("unknown template: {template_id}"))?;
        let target = if pid_lookup == "*" {
            None
        } else {
            core.list(None)
                .map_err(err)?
                .into_iter()
                .find(|p| p.id == pid_lookup)
        };
        let params = match (should_probe, target.as_ref()) {
            (true, Some(p)) => Some(core.resolve_probe_params(p).map_err(|e| e.to_string())),
            _ => None,
        };
        Ok::<_, String>((tpl, target, params))
    })
    .await
    .map_err(err)??;

    let mut discovered_models = Vec::new();
    let mut probe_error = None;
    if let Some(params_res) = probe_params {
        match params_res {
            Ok((base_url, proto, key)) => {
                match probe_models_http(&base_url, proto, key.as_deref(), Duration::from_secs(5))
                    .await
                {
                    Ok(models) => discovered_models = models,
                    Err(e) => probe_error = Some(e),
                }
            }
            Err(e) => probe_error = Some(e),
        }
    }

    let rules = xfade_core::model_map_templates::resolve_template_with_provider(
        &tpl,
        target_provider.as_ref(),
        &provider_id,
        &discovered_models,
    );

    Ok(TemplatePreviewDto {
        rules,
        discovered_models,
        probe_error,
    })
}

fn apply_model_map_template_core(
    core: &Core,
    entries: Vec<ModelMappingDto>,
    replace: bool,
    tool: Option<&str>,
    template_id: Option<&str>,
) -> Result<usize, xfade_core::CoreError> {
    let pairs: Vec<(String, String, String)> = entries
        .into_iter()
        .map(|e| (e.alias, e.provider_id, e.upstream_model))
        .collect();
    let target_tool = tool.unwrap_or("*");
    let Some(plan) = xfade_core::router::plan::build_plan_from_template_entries(
        target_tool,
        template_id,
        &pairs,
        replace,
    ) else {
        return Ok(0);
    };
    let override_count = plan.override_ops.len();
    let receipt =
        core.commit_route_plan(&plan, &xfade_core::router::plan::ApplyOptions::default())?;
    Ok(receipt.applied_cells + override_count)
}

#[tauri::command]
pub async fn apply_model_map_template(
    state: State<'_, AppState>,
    entries: Vec<ModelMappingDto>,
    replace: bool,
    tool: Option<String>,
    template_id: Option<String>,
) -> CmdResult<usize> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        apply_model_map_template_core(
            &core,
            entries,
            replace,
            tool.as_deref(),
            template_id.as_deref(),
        )
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn list_model_map_profiles(
    state: State<'_, AppState>,
) -> CmdResult<Vec<ModelMapProfileDto>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let profiles = core.db().list_model_map_profiles().map_err(err)?;
        Ok(profiles
            .into_iter()
            .map(|p| ModelMapProfileDto {
                rule_count: p.mappings.values().map(|m| m.len()).sum(),
                name: p.name,
                description: p.description,
                is_active: p.is_active,
                updated_at: p.updated_at,
            })
            .collect())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn save_model_map_profile(
    state: State<'_, AppState>,
    name: String,
    description: Option<String>,
) -> CmdResult<()> {
    let core = state.core.clone();
    let desc = description.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        core.db().save_model_map_profile(&name, &desc, None)
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn switch_model_map_profile(
    state: State<'_, AppState>,
    name: String,
    replace: bool,
) -> CmdResult<usize> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().switch_model_map_profile(&name, replace))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn delete_model_map_profile(state: State<'_, AppState>, name: String) -> CmdResult<bool> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().delete_model_map_profile(&name))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn security_doctor(state: State<'_, AppState>) -> CmdResult<SecurityDoctorReport> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.security_doctor())
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn security_doctor_fix(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.security_doctor_fix())
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn get_routing_matrix(
    state: State<'_, AppState>,
    tool: String,
) -> CmdResult<xfade_core::router::plan::RoutingMatrixView> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let rt = core.runtime_snapshot(std::time::Duration::from_millis(300));
        core.get_routing_matrix(&tool, rt.as_ref())
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn explain_route(
    state: State<'_, AppState>,
    tool: String,
    raw_model: String,
) -> CmdResult<xfade_core::router::execution::ExplainResult> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let rt = core.runtime_snapshot(std::time::Duration::from_millis(300));
        core.explain_route(&tool, &raw_model, rt.as_ref())
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn build_preset_plan(
    state: State<'_, AppState>,
    preset_id: String,
    tool: String,
    provider_id: Option<String>,
    replace: Option<bool>,
    replace_all: Option<bool>,
) -> CmdResult<xfade_core::router::plan::RoutePlan> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.build_preset_plan(
            &preset_id,
            &tool,
            replace.unwrap_or(false),
            replace_all.unwrap_or(false),
            provider_id.as_deref(),
        )
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn suggest_route_plan(
    state: State<'_, AppState>,
    tool: String,
    strategy: xfade_core::router::plan::SuggestStrategy,
) -> CmdResult<xfade_core::router::plan::RoutePlan> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.suggest_route_plan(&tool, strategy))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn preview_route_plan(
    state: State<'_, AppState>,
    plan: xfade_core::router::plan::RoutePlan,
    force_overwrite_manual: Option<bool>,
) -> CmdResult<xfade_core::router::plan::PlanPreview> {
    let core = state.core.clone();
    let opts = xfade_core::router::plan::ApplyOptions {
        force_overwrite_manual: force_overwrite_manual.unwrap_or(false),
        dry_run_days: 7,
    };
    tauri::async_runtime::spawn_blocking(move || core.preview_route_plan(&plan, &opts))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn commit_route_plan(
    state: State<'_, AppState>,
    plan: xfade_core::router::plan::RoutePlan,
    force_overwrite_manual: Option<bool>,
) -> CmdResult<xfade_core::router::plan::CommitReceipt> {
    let core = state.core.clone();
    let opts = xfade_core::router::plan::ApplyOptions {
        force_overwrite_manual: force_overwrite_manual.unwrap_or(false),
        dry_run_days: 7,
    };
    tauri::async_runtime::spawn_blocking(move || core.commit_route_plan(&plan, &opts))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn undo_route_change(
    state: State<'_, AppState>,
    tool: String,
    snapshot_id: Option<String>,
) -> CmdResult<xfade_core::router::plan::CommitReceipt> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        core.undo_route_change(&tool, snapshot_id.as_deref())
    })
    .await
    .map_err(err)?
    .map_err(err)
}

#[tauri::command]
pub async fn refresh_provider_catalog(
    state: State<'_, AppState>,
    provider_id: Option<String>,
) -> CmdResult<xfade_core::CatalogRefreshReport> {
    state
        .core
        .refresh_provider_catalog(provider_id.as_deref())
        .await
        .map_err(err)
}

fn push_candidate(
    out: &mut Vec<ModelCandidateDto>,
    index: &mut std::collections::HashMap<String, usize>,
    id: &str,
    source: ModelCandidateSource,
    context_window: Option<u32>,
) {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(&i) = index.get(trimmed) {
        if out[i].context_window.is_none() {
            out[i].context_window = context_window;
        }
        return;
    }
    index.insert(trimmed.to_string(), out.len());
    out.push(ModelCandidateDto {
        id: trimmed.to_string(),
        source,
        context_window,
    });
}

fn parse_candidate_tool(tool: Option<&str>) -> Option<ToolKind> {
    let raw = tool.map(str::trim).filter(|s| !s.is_empty() && *s != "*")?;
    let canon = ToolKind::canonical_str(raw);
    ToolKind::ALL.into_iter().find(|k| k.as_str() == canon)
}

fn build_model_candidates(
    core: &Core,
    provider_id: Option<&str>,
    tool: Option<&str>,
) -> CmdResult<Vec<ModelCandidateDto>> {
    let scope = provider_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*");
    let tool_filter = parse_candidate_tool(tool);
    let providers = core.list(tool_filter).map_err(err)?;
    let allowed_providers: Option<HashSet<&str>> = if tool_filter.is_some() && scope.is_none() {
        Some(providers.iter().map(|p| p.id.as_str()).collect())
    } else {
        None
    };

    let mut out = Vec::new();
    let mut index = std::collections::HashMap::new();

    let rows = core.db().list_provider_catalog(scope).map_err(err)?;
    for row in rows {
        if allowed_providers
            .as_ref()
            .is_some_and(|set| !set.contains(row.provider_id.as_str()))
        {
            continue;
        }
        push_candidate(
            &mut out,
            &mut index,
            &row.model_id,
            ModelCandidateSource::Catalog,
            row.context_window,
        );
    }

    let history = core.db().list_successful_provider_models(30).map_err(err)?;
    match scope {
        Some(pid) => {
            for m in history.get(pid).into_iter().flatten() {
                push_candidate(&mut out, &mut index, m, ModelCandidateSource::History, None);
            }
        }
        None => {
            for (pid, models) in &history {
                if allowed_providers
                    .as_ref()
                    .is_some_and(|set| !set.contains(pid.as_str()))
                {
                    continue;
                }
                for m in models {
                    push_candidate(&mut out, &mut index, m, ModelCandidateSource::History, None);
                }
            }
        }
    }

    for p in &providers {
        if scope.is_some_and(|pid| p.id != pid) {
            continue;
        }
        for id in xfade_core::adapters::model_ids(&p.extra) {
            push_candidate(
                &mut out,
                &mut index,
                &id,
                ModelCandidateSource::Configured,
                None,
            );
        }
    }

    Ok(out)
}

#[tauri::command]
pub async fn list_model_candidates(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    tool: Option<String>,
) -> CmdResult<Vec<ModelCandidateDto>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        build_model_candidates(&core, provider_id.as_deref(), tool.as_deref())
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn list_model_overrides(
    state: State<'_, AppState>,
    tool: Option<String>,
) -> CmdResult<Vec<xfade_core::store::db::ModelOverrideRow>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.list_model_overrides(tool.as_deref()))
        .await
        .map_err(err)?
        .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfade_core::models::ToolKind;

    #[test]
    fn list_presets_converts() {
        let v = presets_for(ToolKind::Codex)
            .into_iter()
            .map(PresetDto::from)
            .collect::<Vec<_>>();
        assert!(v.iter().any(|p| p.id == "official" && p.is_official));
        assert!(v.iter().any(|p| p.id == "local-proxy" && !p.is_official));
    }

    #[test]
    fn mask_key_handles_short_and_utf8_safely() {
        assert_eq!(mask_key("short"), "••••");
        assert_eq!(mask_key("sk-中文测试1234567890"), "sk-…7890");
        assert_eq!(mask_key("sk-ant-1234567890abcd"), "sk-…abcd");
    }

    #[test]
    fn routes_dto_roundtrips_route_models() {
        let mut route_models = BTreeMap::new();
        route_models.insert("ds".to_string(), "deepseek-chat".to_string());
        let dto = RoutesDto {
            routes: vec!["ds".to_string()],
            model_override: None,
            target_protocol: "chat".to_string(),
            route_models,
        };
        let json = serde_json::to_string(&dto).unwrap();
        let parsed: RoutesDto = serde_json::from_str(&json).unwrap();
        assert_eq!(
            parsed.route_models.get("ds").map(String::as_str),
            Some("deepseek-chat")
        );
    }

    fn test_core(dir: &tempfile::TempDir) -> Core {
        Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            std::sync::Arc::new(xfade_core::store::secrets::MockStore::default()),
        )
        .unwrap()
    }

    #[test]
    fn update_provider_reapplies_active_config_and_preserves_original_keys() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);
        let mut p = Provider::new("p1", ToolKind::Codex, Some("https://old.example/v1".into()));
        p.extra = serde_json::json!({
            "model": "gpt-old",
            "_original_model": "o3",
        });
        core.add_provider(p, Some("test-key-initial")).unwrap();
        core.use_provider(ToolKind::Codex, "p1", true).unwrap();

        update_provider_core(
            &core,
            UpdateProviderInput {
                id: "p1".into(),
                tool: ToolKind::Codex,
                base_url: Some("https://new.example/v1".into()),
                key: None,
                protocol: Some(ProviderProtocol::Responses),
                extra: serde_json::json!({ "model": "gpt-new" }),
            },
        )
        .unwrap();

        let saved = core.current(ToolKind::Codex).unwrap().unwrap();
        assert_eq!(saved.base_url.as_deref(), Some("https://new.example/v1"));
        assert_eq!(saved.protocol, ProviderProtocol::Responses);
        assert_eq!(saved.extra["model"], "gpt-new");
        assert_eq!(saved.extra["_original_model"], "o3");
        let codex_cfg =
            std::fs::read_to_string(dir.path().join("home/.codex/config.toml")).unwrap();
        assert!(codex_cfg.contains("https://new.example/v1"));
        assert!(codex_cfg.contains("gpt-new"));
    }

    #[test]
    fn apply_model_map_template_writes_route_plan_v2_and_matches_explain_route() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);
        let p = Provider::new(
            "ant-a",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        );
        core.add_provider(p, Some("test-ant-key")).unwrap();
        core.set_tool_routes("claude", &["ant-a".into()], None, "messages")
            .unwrap();

        let entries = vec![
            ModelMappingDto {
                alias: "opus".into(),
                provider_id: "ant-a".into(),
                upstream_model: "claude-opus-5-5".into(),
            },
            ModelMappingDto {
                alias: "sonnet".into(),
                provider_id: "ant-a".into(),
                upstream_model: "claude-sonnet-5-5".into(),
            },
            ModelMappingDto {
                alias: "haiku".into(),
                provider_id: "ant-a".into(),
                upstream_model: "claude-haiku-5-5".into(),
            },
        ];

        let applied = apply_model_map_template_core(
            &core,
            entries,
            false,
            Some("claude-code"),
            Some("claude-code-standard"),
        )
        .unwrap();
        assert_eq!(applied, 3);

        let matrix = core.get_routing_matrix("claude", None).unwrap();
        assert_eq!(matrix.cells.len(), 3);
        let explained = core
            .explain_route("claude", "claude-sonnet-5-5[1m]", None)
            .unwrap();
        assert_eq!(explained.entries.len(), 1);
        assert_eq!(explained.entries[0].route_id, "ant-a");
        assert_eq!(
            explained.entries[0].model_override.as_deref(),
            Some("claude-sonnet-5-5")
        );
    }

    #[test]
    fn proxy_flags_roundtrip_all_four_switches() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);

        let initial = get_proxy_flags_core(&core).unwrap();
        assert!(!initial.smart_enabled);
        assert!(!initial.failover_4xx);
        assert!(!initial.handover_auto_inject);
        assert!(initial.routing_v2_exec);

        let updated = set_proxy_flags_core(
            &core,
            ProxyFlagsInput {
                smart_enabled: Some(true),
                failover_4xx: Some(true),
                handover_auto_inject: Some(true),
                routing_v2_exec: Some(false),
            },
        )
        .unwrap();
        assert!(updated.smart_enabled);
        assert!(updated.failover_4xx);
        assert!(updated.handover_auto_inject);
        assert!(!updated.routing_v2_exec);

        let partial = set_proxy_flags_core(
            &core,
            ProxyFlagsInput {
                failover_4xx: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(partial.smart_enabled);
        assert!(!partial.failover_4xx);
        assert!(partial.handover_auto_inject);
        assert!(!partial.routing_v2_exec);
    }

    #[test]
    fn config_timeouts_set_preserve_and_reset_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);

        let set_input: ConfigInput =
            serde_json::from_str(r#"{"ttft_timeout_secs": 120, "idle_timeout_secs": 75}"#).unwrap();
        let after_set = set_config_core(&core, set_input).unwrap();
        assert_eq!(after_set.ttft_timeout_secs, Some(120));
        assert_eq!(after_set.idle_timeout_secs, Some(75));

        let omit_input: ConfigInput = serde_json::from_str(r#"{"model": "gpt-test"}"#).unwrap();
        let after_omit = set_config_core(&core, omit_input).unwrap();
        assert_eq!(after_omit.ttft_timeout_secs, Some(120));
        assert_eq!(after_omit.idle_timeout_secs, Some(75));

        let reset_input: ConfigInput =
            serde_json::from_str(r#"{"ttft_timeout_secs": null, "idle_timeout_secs": null}"#)
                .unwrap();
        let after_reset = set_config_core(&core, reset_input).unwrap();
        assert_eq!(after_reset.ttft_timeout_secs, None);
        assert_eq!(after_reset.idle_timeout_secs, None);

        let zero_input: ConfigInput = serde_json::from_str(r#"{"ttft_timeout_secs": 0}"#).unwrap();
        assert!(set_config_core(&core, zero_input).is_err());
    }

    #[test]
    fn tool_tabs_visible_tools_and_default_tool_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);

        let initial = get_tool_tabs_core(&core).unwrap();
        assert_eq!(initial.visible_tools, None);
        assert_eq!(
            initial.resolved_visible_tools,
            vec![ToolKind::ClaudeCode, ToolKind::Codex]
        );
        assert_eq!(initial.default_tool, ToolKind::ClaudeCode);

        let after_set =
            set_tool_tabs_core(&core, Some(vec![ToolKind::ClaudeCode, ToolKind::Cline])).unwrap();
        assert_eq!(
            after_set.visible_tools,
            Some(vec!["claude".to_string(), "cline".to_string()])
        );
        assert_eq!(
            after_set.resolved_visible_tools,
            vec![ToolKind::ClaudeCode, ToolKind::Cline]
        );

        // Other config saves must not disturb explicit visible_tools.
        let other_cfg: ConfigInput = serde_json::from_str(r#"{"model": "m2"}"#).unwrap();
        set_config_core(&core, other_cfg).unwrap();
        let after_other = get_tool_tabs_core(&core).unwrap();
        assert_eq!(
            after_other.resolved_visible_tools,
            vec![ToolKind::ClaudeCode, ToolKind::Cline]
        );

        let after_reset = set_tool_tabs_core(&core, None).unwrap();
        assert_eq!(after_reset.visible_tools, None);
        assert_eq!(
            after_reset.resolved_visible_tools,
            vec![ToolKind::ClaudeCode, ToolKind::Codex]
        );
    }

    #[test]
    fn list_model_candidates_dedupes_and_orders_catalog_history_configured() {
        let dir = tempfile::tempdir().unwrap();
        let core = test_core(&dir);
        let mut p1 = Provider::new("p1", ToolKind::ClaudeCode, Some("http://p1".into()));
        p1.extra = serde_json::json!({
            "model": "cfg-m",
            "model_list": ["cat-m"]
        });
        core.add_provider(p1, Some("sk-test")).unwrap();
        core.add_provider(
            Provider::new("other", ToolKind::ClaudeCode, Some("http://other".into())),
            Some("sk-other"),
        )
        .unwrap();

        core.db()
            .upsert_provider_catalog_batch("p1", &["cat-m".to_string(), "only-cat".to_string()])
            .unwrap();
        core.db()
            .upsert_provider_catalog_batch("other", &["other-only".to_string()])
            .unwrap();

        for model in ["hist-m", "cat-m"] {
            core.db()
                .insert_request_log(&xfade_core::store::db::RequestLog {
                    ts: "2099-01-01T00:00:00Z".to_string(),
                    endpoint: "/v1/messages".into(),
                    model: Some(model.into()),
                    provider_id: "p1".into(),
                    tool: "claude".into(),
                    status: 200,
                    prompt_tokens: 10,
                    completion_tokens: 5,
                    cached_prompt_tokens: 0,
                    cache_write_tokens: 0,
                    duration_ms: 10,
                    error: None,
                    session_id: None,
                    cost_usd_micros: 0,
                    route_match_status: None,
                    matched_tier: None,
                    match_layer: None,
                })
                .unwrap();
        }

        let mut codex_p1 = Provider::new("p1", ToolKind::Codex, Some("http://codex-p1".into()));
        codex_p1.extra = serde_json::json!({ "model": "codex-only-cfg" });
        core.add_provider(codex_p1, Some("sk-codex")).unwrap();

        let got = build_model_candidates(&core, Some("p1"), Some("claude")).unwrap();
        let summary: Vec<(&str, ModelCandidateSource, Option<u32>)> = got
            .iter()
            .map(|c| (c.id.as_str(), c.source, c.context_window))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("cat-m", ModelCandidateSource::Catalog, None),
                ("only-cat", ModelCandidateSource::Catalog, None),
                ("hist-m", ModelCandidateSource::History, None),
                ("cfg-m", ModelCandidateSource::Configured, None),
            ]
        );

        let codex_got = build_model_candidates(&core, Some("p1"), Some("codex")).unwrap();
        assert!(codex_got.iter().any(|c| c.id == "codex-only-cfg"));
        assert!(!codex_got.iter().any(|c| c.id == "cfg-m"));

        let codex_all = build_model_candidates(&core, None, Some("codex")).unwrap();
        assert!(!codex_all.iter().any(|c| c.id == "other-only"));

        let other = build_model_candidates(&core, Some("other"), Some("claude")).unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].id, "other-only");
    }

    #[test]
    fn push_candidate_keeps_first_source_and_backfills_context_window() {
        let mut out = Vec::new();
        let mut index = std::collections::HashMap::new();
        push_candidate(
            &mut out,
            &mut index,
            "  shared-m  ",
            ModelCandidateSource::Catalog,
            None,
        );
        push_candidate(
            &mut out,
            &mut index,
            "shared-m",
            ModelCandidateSource::History,
            Some(200_000),
        );
        push_candidate(
            &mut out,
            &mut index,
            "   ",
            ModelCandidateSource::Configured,
            Some(128_000),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "shared-m");
        assert_eq!(out[0].source, ModelCandidateSource::Catalog);
        assert_eq!(out[0].context_window, Some(200_000));
    }
}
