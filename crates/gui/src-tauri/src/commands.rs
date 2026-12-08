use crate::dto::{
    AddProviderInput, ConfigDto, ConfigInput, ModelMapDto, ModelMapProfileDto, ModelMapTemplateDto,
    ModelMappingDto, PresetDto, ProxyStatus, RoutesDto, TemplatePreviewDto, TemplateSyncDto,
    UpdateProviderInput,
};
use crate::state::AppState;
use std::collections::BTreeMap;
use std::time::Duration;
use tauri::State;
use xfade_core::models::{Provider, ProviderProtocol, ToolKind};
use xfade_core::presets::presets_for;
use xfade_core::security::doctor::SecurityDoctorReport;
use xfade_core::service::{probe_latency, probe_models_http, probe_target};
use xfade_core::store::db::{RequestLog, StatsGroupBy, StatsRow};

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

#[tauri::command]
pub async fn update_provider(
    state: State<'_, AppState>,
    input: UpdateProviderInput,
) -> CmdResult<()> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), xfade_core::CoreError> {
        let mut p = core
            .list(Some(input.tool))?
            .into_iter()
            .find(|p| p.id == input.id)
            .ok_or_else(|| {
                xfade_core::CoreError::ProviderNotFound(format!("{}/{}", input.tool, input.id))
            })?;
        let was_active = p.is_active;
        let direct = was_active && core.is_direct(p.tool).unwrap_or(false);
        p.base_url = input.base_url;
        p.protocol = match input.protocol {
            Some(proto) => proto,
            None => Provider::new(&p.id, p.tool, p.base_url.clone()).protocol,
        };
        p.extra = input.extra;
        core.update_provider(&p, input.key.as_deref())?;
        if was_active {
            core.use_provider(p.tool, &p.id, direct)?;
        }
        Ok(())
    })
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
        .map_err(err)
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

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> CmdResult<ConfigDto> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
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
        }
    })
    .await
    .map_err(err)
}

#[tauri::command]
pub async fn set_config(state: State<'_, AppState>, input: ConfigInput) -> CmdResult<ConfigDto> {
    let core = state.core.clone();
    let res: Result<ConfigDto, xfade_core::CoreError> = tauri::async_runtime::spawn_blocking(
        move || -> Result<ConfigDto, xfade_core::CoreError> {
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
            if let Some(k) = input
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
            {
                core.set_global_api_key(k)?;
            }
            let cfg = core.config();
            let api_key = core.global_api_key();
            Ok(ConfigDto {
                secrets: cfg.secrets.to_string(),
                base_url: cfg.base_url,
                model: cfg.model,
                api: cfg.api,
                api_key: api_key.as_ref().map(|k| mask_key(k)),
                keychain_allow_all: cfg.keychain_allow_all,
                require_client_token: cfg.require_client_token,
            })
        },
    )
    .await
    .map_err(err)?;
    res.map_err(err)
}

// ----- proxy / routes / stats / logs -----

#[tauri::command]
pub async fn proxy_start(
    app: tauri::AppHandle,
    host: String,
    port: u16,
    auth_token: Option<String>,
) -> CmdResult<ProxyStatus> {
    // Run `xfade serve install` via the sidecar (the GUI self-installs the daemon, no CLI pre-install needed).
    crate::daemon_ctl::start(&app, host, port, auth_token).await?;
    for _ in 0..8 {
        let s = crate::daemon_ctl::status_from_config().await;
        if s.running {
            return Ok(s);
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    Ok(crate::daemon_ctl::status_from_config().await)
}

#[tauri::command]
pub async fn proxy_stop() -> CmdResult<ProxyStatus> {
    crate::daemon_ctl::stop().await?;
    Ok(crate::daemon_ctl::status_from_config().await)
}

#[tauri::command]
pub async fn proxy_restart(app: tauri::AppHandle) -> CmdResult<ProxyStatus> {
    crate::daemon_ctl::restart(&app).await?;
    for _ in 0..8 {
        let s = crate::daemon_ctl::status_from_config().await;
        if s.running {
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(crate::daemon_ctl::status_from_config().await)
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

#[tauri::command]
pub async fn apply_model_map_template(
    state: State<'_, AppState>,
    entries: Vec<ModelMappingDto>,
    replace: bool,
) -> CmdResult<usize> {
    let core = state.core.clone();
    let pairs: Vec<(String, String, String)> = entries
        .into_iter()
        .map(|e| (e.alias, e.provider_id, e.upstream_model))
        .collect();
    tauri::async_runtime::spawn_blocking(move || {
        core.db().apply_model_mappings_batch(&pairs, replace)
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

#[tauri::command]
pub async fn list_model_overrides(
    state: State<'_, AppState>,
    tool: Option<String>,
) -> CmdResult<Vec<xfade_core::store::db::ModelOverrideRow>> {
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || core.db().list_model_overrides(tool.as_deref()))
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
}
