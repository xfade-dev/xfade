mod commands;
mod daemon_ctl;
mod dto;
mod state;
mod tray;

use state::AppState;
use tauri::Manager;
use tauri_plugin_autostart::MacosLauncher;
use xfade_core::Core;

fn build_core() -> Result<Core, String> {
    Core::from_env().map_err(|e| e.to_string())
}

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let core = build_core().expect("failed to init core");
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        show_main_window(app);
    }));
    let app = builder
        .manage(AppState::new(core))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_providers,
            commands::add_provider,
            commands::update_provider,
            commands::remove_provider,
            commands::use_provider,
            commands::is_tool_direct,
            commands::current_provider,
            commands::list_presets,
            commands::import_provider,
            commands::list_backups,
            commands::restore_backup,
            commands::get_config,
            commands::set_config,
            commands::get_tool_tabs,
            commands::set_tool_tabs,
            commands::get_proxy_flags,
            commands::set_proxy_flags,
            commands::proxy_start,
            commands::proxy_stop,
            commands::proxy_restart,
            commands::proxy_status,
            commands::get_routes,
            commands::set_routes,
            commands::clear_routes,
            commands::stats,
            commands::recent_logs,
            commands::probe_provider_latency,
            commands::probe_provider_models,
            commands::probe_models_adhoc,
            commands::get_model_map,
            commands::set_model_mapping,
            commands::remove_model_mapping,
            commands::set_models_merge,
            commands::list_model_map_templates,
            commands::sync_model_map_templates,
            commands::preview_model_map_template,
            commands::apply_model_map_template,
            commands::list_model_map_profiles,
            commands::save_model_map_profile,
            commands::switch_model_map_profile,
            commands::delete_model_map_profile,
            commands::security_doctor,
            commands::security_doctor_fix,
            commands::get_routing_matrix,
            commands::explain_route,
            commands::get_tool_routes,
            commands::set_tool_routes,
            commands::build_preset_plan,
            commands::suggest_route_plan,
            commands::preview_route_plan,
            commands::commit_route_plan,
            commands::undo_route_change,
            commands::refresh_provider_catalog,
            commands::list_model_candidates,
            commands::list_model_overrides,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .setup(|app| {
            // Register bundled `xfade` sidecar path so `Core::use_provider` /
            // `ensure_gateway_running` never spawns `xfade-desktop` itself.
            xfade_core::daemon_spawner::disallow_current_exe_fallback();
            if let Ok(exe_dir) = std::env::current_exe().and_then(|p| {
                p.parent()
                    .map(|d| d.to_path_buf())
                    .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no parent"))
            }) {
                let candidates: &[&str] = if cfg!(windows) {
                    &[
                        "xfade.exe",
                        "xfade-x86_64-pc-windows-msvc.exe",
                        "xfade-aarch64-pc-windows-msvc.exe",
                    ]
                } else {
                    &["xfade"]
                };
                if let Some(found) = candidates
                    .iter()
                    .map(|name| exe_dir.join(name))
                    .find(|p| p.exists())
                {
                    xfade_core::daemon_spawner::set_daemon_exe(found);
                }
            }
            tray::build(app.handle())?;
            #[cfg(target_os = "macos")]
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    match daemon_ctl::repair_stale_launch_agent(&handle).await {
                        Ok(true) => log::info!("re-pointed xfade LaunchAgent at bundled sidecar"),
                        Ok(false) => {}
                        Err(e) => log::warn!("failed to repair xfade LaunchAgent: {e}"),
                    }
                });
            }
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            // Autostart is user-controlled via the tray's "Launch at login" checkbox;
            // it is NOT force-enabled here.
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } = event
        {
            if !has_visible_windows {
                show_main_window(app_handle);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app_handle, event);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn desktop_naming_keeps_brand_and_cli_distinct() {
        assert_eq!(env!("CARGO_PKG_NAME"), "xfade-desktop");
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["productName"], "Xfade");
        assert_eq!(config["app"]["windows"][0]["title"], "Xfade");
        assert_eq!(config["bundle"]["externalBin"][0], "binaries/xfade");
        assert!(config.get("mainBinaryName").is_none());
        let package: serde_json::Value =
            serde_json::from_str(include_str!("../../package.json")).unwrap();
        assert_eq!(package["name"], "xfade-desktop");
    }
}
