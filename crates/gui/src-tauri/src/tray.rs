use crate::daemon_ctl;
use crate::dto::ProxyStatus;
use crate::state::AppState;
use std::str::FromStr;
use tauri::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_autostart::ManagerExt;
use xfade_core::models::ToolKind;

const POLL_INTERVAL_SECS: u64 = 5;

/// Build the system tray icon and start the status-refresh loop.
pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Xfade")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        })
        .on_menu_event(on_menu_event);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;

    // Rebuild the menu immediately, then poll every 5s (refresh run state + autostart).
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            refresh_menu(&app).await;
            tokio::time::sleep(std::time::Duration::from_secs(POLL_INTERVAL_SECS)).await;
        }
    });
    Ok(())
}

/// Trigger an immediate asynchronous tray menu refresh after state-changing actions.
pub fn trigger_refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        refresh_menu(&app).await;
    });
}

fn toggle_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let visible = w.is_visible().unwrap_or(false);
        let minimized = w.is_minimized().unwrap_or(false);
        if visible && !minimized {
            let _ = w.hide();
        } else {
            crate::show_main_window(app);
        }
    }
}

type ToolProviderMenuData = (ToolKind, Vec<xfade_core::models::Provider>, Option<String>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolMenuSignature {
    tool: ToolKind,
    current: Option<String>,
    providers: Vec<String>,
}

/// Signature of the dynamic tray-menu content. The menu is rebuilt (and
/// re-installed via `set_menu`) only when this changes. Rebuilding it on a
/// fixed timer regardless of content is a known source of Windows tray-menu
/// click glitches: replacing the native `HMENU` while the user is opening or
/// clicking the menu can drop the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuSignature {
    running: bool,
    managed: bool,
    auth_enabled: bool,
    auth_error: bool,
    host: Option<String>,
    port: Option<u16>,
    autostart: bool,
    tools: Vec<ToolMenuSignature>,
}

fn menu_signature(
    status: &ProxyStatus,
    autostart: bool,
    tool_data: &[ToolProviderMenuData],
) -> MenuSignature {
    MenuSignature {
        running: status.running,
        managed: status.managed,
        auth_enabled: status.auth_enabled,
        auth_error: status.auth_error,
        host: status.host.clone(),
        port: status.port,
        autostart,
        tools: tool_data
            .iter()
            .map(|(tool, providers, current)| ToolMenuSignature {
                tool: *tool,
                current: current.clone(),
                providers: providers.iter().map(|p| p.id.clone()).collect(),
            })
            .collect(),
    }
}

fn last_menu_signature() -> &'static std::sync::Mutex<Option<MenuSignature>> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<MenuSignature>>> =
        std::sync::OnceLock::new();
    LAST.get_or_init(|| std::sync::Mutex::new(None))
}

/// Query the daemon status, autostart state, and provider list off the async
/// executor, then rebuild the tray menu in place **if its content changed**.
async fn refresh_menu(app: &AppHandle) {
    let status = daemon_ctl::status_from_config().await;
    let core = app.state::<AppState>().core.clone();
    let app_for_auto = app.clone();
    let Ok((autostart, tool_data)) = tauri::async_runtime::spawn_blocking(move || {
        let autostart = app_for_auto.autolaunch().is_enabled().unwrap_or(false);
        let data: Vec<ToolProviderMenuData> = ToolKind::ALL
            .iter()
            .map(|&tool| {
                let providers = core.list(Some(tool)).unwrap_or_default();
                let current_id = core.current(tool).ok().flatten().map(|p| p.id);
                (tool, providers, current_id)
            })
            .collect();
        (autostart, data)
    })
    .await
    else {
        return;
    };

    // Skip rebuilding the native menu when nothing visible changed.
    let sig = menu_signature(&status, autostart, &tool_data);
    {
        let mut last = last_menu_signature()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&sig) {
            return;
        }
        *last = Some(sig);
    }

    let Ok(menu) = build_menu(app, &status, autostart, &tool_data) else {
        return;
    };
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_menu(Some(menu));
    }
}

fn format_status_label(status: &ProxyStatus) -> String {
    if status.running {
        let ext = if !status.managed { " (external)" } else { "" };
        let auth = if status.auth_error {
            " (auth mismatch)"
        } else if status.auth_enabled {
            " (auth)"
        } else {
            ""
        };
        match (&status.host, status.port) {
            (Some(h), Some(p)) => format!("Running {h}:{p}{auth}{ext}"),
            _ => format!("Running{auth}{ext}"),
        }
    } else {
        "Stopped".to_string()
    }
}

fn build_menu(
    app: &AppHandle,
    status: &ProxyStatus,
    autostart: bool,
    tool_data: &[ToolProviderMenuData],
) -> tauri::Result<Menu<Wry>> {
    let status_text = format_status_label(status);
    let status_item = MenuItem::with_id(app, "status", status_text, false, None::<&str>)?;
    let start = MenuItem::with_id(app, "start", "Start proxy", !status.running, None::<&str>)?;
    let stop = MenuItem::with_id(
        app,
        "stop",
        "Stop proxy",
        status.running && status.managed,
        None::<&str>,
    )?;
    let autostart_item = CheckMenuItem::with_id(
        app,
        "autostart",
        "Launch at login",
        true,
        autostart,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let show = MenuItem::with_id(app, "show", "Open Xfade", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Xfade", true, None::<&str>)?;
    let provider_submenus: Vec<Submenu<Wry>> = tool_data
        .iter()
        .map(|(tool, providers, current_id)| {
            provider_submenu(app, tool.label(), *tool, providers, current_id.as_deref())
        })
        .collect::<tauri::Result<_>>()?;
    let provider_refs: Vec<&dyn IsMenuItem<Wry>> = provider_submenus
        .iter()
        .map(|s| s as &dyn IsMenuItem<Wry>)
        .collect();
    let mut items: Vec<&dyn IsMenuItem<Wry>> =
        vec![&status_item, &start, &stop, &autostart_item, &sep1];
    items.extend(provider_refs);
    items.push(&sep2);
    items.push(&show);
    items.push(&quit);
    Menu::with_items(app, &items)
}

fn provider_submenu(
    app: &AppHandle,
    label: &str,
    tool: ToolKind,
    providers: &[xfade_core::models::Provider],
    current_id: Option<&str>,
) -> tauri::Result<Submenu<Wry>> {
    let items: Vec<MenuItem<Wry>> = providers
        .iter()
        .map(|p| {
            let mark = if current_id == Some(p.id.as_str()) {
                "✓ "
            } else {
                ""
            };
            MenuItem::with_id(
                app,
                format!("use:{}:{}", tool.as_str(), p.id),
                format!("{mark}{}", p.id),
                true,
                None::<&str>,
            )
        })
        .collect::<tauri::Result<_>>()?;
    if items.is_empty() {
        let empty = MenuItem::with_id(
            app,
            format!("empty:{}", tool.as_str()),
            "(no providers)",
            false,
            None::<&str>,
        )?;
        Submenu::with_items(app, label, true, &[&empty])
    } else {
        let refs: Vec<&dyn IsMenuItem<Wry>> =
            items.iter().map(|i| i as &dyn IsMenuItem<Wry>).collect();
        Submenu::with_items(app, label, true, &refs)
    }
}

fn on_menu_event(app: &AppHandle, e: MenuEvent) {
    let id = e.id().as_ref().to_string();
    match id.as_str() {
        "show" => {
            crate::show_main_window(app);
        }
        "start" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let cfg = tauri::async_runtime::spawn_blocking(daemon_ctl::config)
                    .await
                    .ok()
                    .flatten();
                let (h, p, t) = cfg.map(|c| (c.host, c.port, c.auth_token)).unwrap_or((
                    "127.0.0.1".into(),
                    24860,
                    None,
                ));
                let _ = daemon_ctl::start(&app, h, p, t).await;
                refresh_menu(&app).await;
            });
        }
        "stop" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = daemon_ctl::stop().await;
                refresh_menu(&app).await;
            });
        }
        "autostart" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let app_for_toggle = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let autolaunch = app_for_toggle.autolaunch();
                    let enabled = autolaunch.is_enabled().unwrap_or(false);
                    let _ = if enabled {
                        autolaunch.disable()
                    } else {
                        autolaunch.enable()
                    };
                })
                .await;
                refresh_menu(&app).await;
            });
        }
        "quit" => {
            // Exit immediately instead of relying on the event loop to pump
            // `RunEvent::ExitRequested`. On Windows the tray menu selection is
            // dispatched synchronously from inside `TrackPopupMenu`'s nested
            // modal loop, so an `app.exit(0)` request only takes effect once the
            // outer event loop next runs — which made "Quit" appear to do
            // nothing. Exit the process directly here.
            //
            // Do NOT call `cleanup_before_exit()` first: it clears the tray
            // icons, and we are still on the stack of that tray's `HMENU`
            // dispatch. A background `xfade serve` the user started stays
            // running by design (use "Stop proxy" to stop it); the OS reclaims
            // the GUI process's own resources.
            std::process::exit(0);
        }
        s if s.starts_with("use:") => {
            let parts: Vec<&str> = s.splitn(3, ':').collect();
            if parts.len() == 3 {
                let tool = match ToolKind::from_str(parts[1]) {
                    Ok(t) => t,
                    Err(_) => return,
                };
                let id = parts[2].to_string();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let app_for_use = app.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        let state = app_for_use.state::<AppState>();
                        let _ = state.core.use_provider(tool, &id, false);
                    })
                    .await;
                    refresh_menu(&app).await;
                });
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_status_label_surfaces_auth_mismatch() {
        let s = ProxyStatus {
            running: true,
            managed: true,
            port: Some(24860),
            host: Some("127.0.0.1".into()),
            auth_enabled: true,
            auth_error: true,
            circuits: vec![],
        };
        assert_eq!(
            format_status_label(&s),
            "Running 127.0.0.1:24860 (auth mismatch)"
        );
    }

    fn running(port: u16) -> ProxyStatus {
        ProxyStatus {
            running: true,
            managed: true,
            port: Some(port),
            host: Some("127.0.0.1".into()),
            auth_enabled: false,
            auth_error: false,
            circuits: vec![],
        }
    }

    fn tool_data(current: Option<&str>) -> Vec<ToolProviderMenuData> {
        vec![(
            ToolKind::ClaudeCode,
            vec![
                xfade_core::models::Provider::new(
                    "glm",
                    ToolKind::ClaudeCode,
                    Some("http://gw".into()),
                ),
                xfade_core::models::Provider::new(
                    "kimi",
                    ToolKind::ClaudeCode,
                    Some("http://gw2".into()),
                ),
            ],
            current.map(|s| s.to_string()),
        )]
    }

    #[test]
    fn menu_signature_is_stable_for_identical_state() {
        // The 5s poll must not rebuild the native menu when nothing changed.
        let a = menu_signature(&running(24860), false, &tool_data(Some("glm")));
        let b = menu_signature(&running(24860), false, &tool_data(Some("glm")));
        assert_eq!(a, b);
    }

    #[test]
    fn menu_signature_distinguishes_ids_containing_delimiters() {
        let provider = |id: &str| {
            xfade_core::models::Provider::new(id, ToolKind::ClaudeCode, Some("http://gw".into()))
        };
        let packed = vec![(ToolKind::ClaudeCode, vec![provider("a,b")], None)];
        let split = vec![(
            ToolKind::ClaudeCode,
            vec![provider("a"), provider("b")],
            None,
        )];
        assert_ne!(
            menu_signature(&running(24860), false, &packed),
            menu_signature(&running(24860), false, &split),
            "provider ids must compare as values, not packed text"
        );
    }

    #[test]
    fn menu_signature_changes_on_observable_state() {
        let base = menu_signature(&running(24860), false, &tool_data(Some("glm")));
        // run state / port
        assert_ne!(
            base,
            menu_signature(&running(24999), false, &tool_data(Some("glm")))
        );
        // autostart
        assert_ne!(
            base,
            menu_signature(&running(24860), true, &tool_data(Some("glm")))
        );
        // active provider (checkmark moves)
        assert_ne!(
            base,
            menu_signature(&running(24860), false, &tool_data(Some("kimi")))
        );
    }
}
