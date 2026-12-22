use crate::dto::ProxyStatus;
use reqwest::Client;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use tauri::AppHandle;
#[cfg(not(target_os = "windows"))]
use tauri_plugin_shell::ShellExt;
use xfade_core::daemon::{self, DaemonConfig};
use xfade_core::proxy::status::StatusDto;

static STATUS_CLIENT: OnceLock<Client> = OnceLock::new();

fn status_client() -> Option<&'static Client> {
    if let Some(c) = STATUS_CLIENT.get() {
        return Some(c);
    }
    let built = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_millis(500))
        .build()
        .ok()?;
    let _ = STATUS_CLIENT.set(built);
    STATUS_CLIENT.get()
}

fn probe_host(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed == "0.0.0.0" {
        return "127.0.0.1".to_string();
    }
    if trimmed == "::" {
        return "[::1]".to_string();
    }
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        return format!("[{trimmed}]");
    }
    trimmed.to_string()
}

fn resolve_data_dir() -> Option<PathBuf> {
    xfade_core::paths::AppPaths::try_from_env()
        .ok()
        .map(|p| p.data_dir)
}

fn stopped() -> ProxyStatus {
    ProxyStatus {
        running: false,
        managed: false,
        port: None,
        host: None,
        auth_enabled: false,
        auth_error: false,
        circuits: vec![],
    }
}

#[cfg(test)]
pub fn unmanaged_status(
    host: &str,
    port: u16,
    auth_enabled: bool,
    circuits: Vec<xfade_core::proxy::status::CircuitDto>,
) -> ProxyStatus {
    ProxyStatus {
        running: true,
        managed: false,
        port: Some(port),
        host: Some(host.to_string()),
        auth_enabled,
        auth_error: false,
        circuits,
    }
}

/// Read the daemon.json config from `dd` (falling back to the `auth_token` file
/// when `cfg.auth_token` is absent); returns None if not installed.
pub fn config_in_dir(dd: &Path) -> Option<DaemonConfig> {
    let mut cfg = daemon::read(dd)?;
    if cfg.auth_token.as_deref().map_or(true, |t| t.is_empty()) {
        cfg.auth_token = std::fs::read_to_string(daemon::token_file_path(dd))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    Some(cfg)
}

/// Read the daemon.json config (and fall back to the `auth_token` file when
/// `cfg.auth_token` is absent); returns None if not installed.
pub fn config() -> Option<DaemonConfig> {
    config_in_dir(&resolve_data_dir()?)
}

/// Query /__xfade/status. Returns stopped on connection/auth failure.
#[cfg(test)]
pub async fn status(host: &str, port: u16, auth_token: Option<&str>) -> ProxyStatus {
    status_with_managed(host, port, auth_token, true).await
}

async fn status_with_managed(
    host: &str,
    port: u16,
    auth_token: Option<&str>,
    managed: bool,
) -> ProxyStatus {
    let url = format!("http://{}:{port}/__xfade/status", probe_host(host));
    let Some(client) = status_client() else {
        return stopped();
    };
    let mut req = client.get(&url);
    if let Some(t) = auth_token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    match req.send().await {
        Ok(r) if r.status().is_success() => match r.json::<StatusDto>().await {
            Ok(s) => ProxyStatus {
                running: s.running,
                managed,
                port: Some(s.port),
                host: Some(s.host),
                auth_enabled: s.auth_enabled,
                auth_error: false,
                circuits: s.circuits,
            },
            Err(_) => stopped(),
        },
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => ProxyStatus {
            running: true,
            managed,
            port: Some(port),
            host: Some(host.to_string()),
            auth_enabled: true,
            auth_error: true,
            circuits: vec![],
        },
        _ => stopped(),
    }
}

/// Query status per the daemon.json config; falls back to probing 127.0.0.1:24860
/// (reported as `managed: false`) when `daemon.json` is absent.
pub async fn status_from_config() -> ProxyStatus {
    let cfg = tokio::task::spawn_blocking(config).await.ok().flatten();
    match cfg {
        Some(cfg) => {
            status_with_managed(&cfg.host, cfg.port, cfg.auth_token.as_deref(), true).await
        }
        None => {
            let fallback = status_with_managed("127.0.0.1", 24860, None, false).await;
            if fallback.running {
                fallback
            } else {
                stopped()
            }
        }
    }
}

/// Args for `xfade serve install` (host/port/auth_token).
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn install_args(host: &str, port: u16, auth_token: Option<String>) -> Vec<String> {
    let mut v = vec![
        "serve".into(),
        "install".into(),
        "--host".into(),
        host.into(),
        "--port".into(),
        port.to_string(),
    ];
    if let Some(t) = auth_token {
        v.push("--auth-token".into());
        v.push(t);
    }
    v
}

/// Args for foreground `xfade serve` (used by direct process supervision on Windows).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn serve_args(host: &str, port: u16, token_file: Option<&Path>) -> Vec<String> {
    let mut v = vec![
        "serve".into(),
        "--host".into(),
        host.into(),
        "--port".into(),
        port.to_string(),
    ];
    if let Some(tf) = token_file {
        v.push("--auth-token-file".into());
        v.push(tf.display().to_string());
    }
    v
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn daemon_pid_path(data_dir: &Path) -> PathBuf {
    daemon::pid_file_path(data_dir)
}

/// Image file name used to confirm a recorded PID still belongs to the proxy.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn managed_image_name() -> String {
    xfade_core::daemon_spawner::daemon_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "xfade.exe".into()
            } else {
                "xfade".into()
            }
        })
}

/// Executable file name of a live process, or None if it no longer exists.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn process_image_name(pid: u32) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        // `"xfade.exe","1234",...`; a non-match prints an unquoted localized INFO line.
        let name = text.trim().strip_prefix('"')?.split('"').next()?;
        (!name.is_empty()).then(|| name.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let out = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let comm = text.trim();
        if comm.is_empty() {
            return None;
        }
        Path::new(comm)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn image_matches(actual: &str, expected: &str) -> bool {
    if cfg!(windows) {
        actual.eq_ignore_ascii_case(expected)
    } else {
        actual == expected
    }
}

/// True if `host:port` is free: nothing accepts a connection and the address can be bound.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn port_is_free(host: &str, port: u16) -> bool {
    let probe = format!("{}:{port}", probe_host(host));
    if let Ok(sa) = probe.parse::<std::net::SocketAddr>() {
        if std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(150)).is_ok()
        {
            return false;
        }
    }
    let bind_host = match host.trim() {
        h if h.contains(':') && !h.starts_with('[') => format!("[{h}]"),
        h => h.to_string(),
    };
    std::net::TcpListener::bind(format!("{bind_host}:{port}")).is_ok()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn serve_log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("serve.log")
}

/// Persist `daemon.json` and sync the owner-only `auth_token` file under `data_dir`.
/// Returns the token file path when a non-empty token is configured.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn persist_managed_config(
    data_dir: &Path,
    cfg: &DaemonConfig,
) -> Result<Option<PathBuf>, String> {
    daemon::write(data_dir, cfg).map_err(|e| e.to_string())?;
    let token_path = daemon::token_file_path(data_dir);
    match cfg.auth_token.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => {
            xfade_core::fsutil::write_private(&token_path, t.as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(Some(token_path))
        }
        None => {
            let _ = std::fs::remove_file(&token_path);
            Ok(None)
        }
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn terminate_pid(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Stop the directly-supervised proxy recorded in `daemon.pid`, preserving `daemon.json`.
/// The PID is only terminated if its image is still `expected_image` (PIDs get reused after
/// a reboot or crash). Returns true if a live proxy process was terminated.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn stop_managed_process_in_dir(data_dir: &Path, expected_image: &str) -> bool {
    let pid_path = daemon_pid_path(data_dir);
    let Ok(raw) = std::fs::read_to_string(&pid_path) else {
        return false;
    };
    let mut terminated = false;
    if let Ok(pid) = raw.trim().parse::<u32>() {
        if process_image_name(pid).is_some_and(|name| image_matches(&name, expected_image)) {
            terminate_pid(pid);
            terminated = true;
        }
    }
    let _ = std::fs::remove_file(&pid_path);
    terminated
}

/// Spawn a directly-supervised proxy process (`xfade serve`), write `daemon.json` + `daemon.pid`,
/// redirect stdout/stderr to `serve.log`, and wait up to `ready_timeout` for the port to open
/// (or report stderr immediately if the child exits early).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn spawn_managed_process_in_dir(
    exe: &Path,
    data_dir: &Path,
    host: &str,
    port: u16,
    auth_token: Option<String>,
    ready_timeout: std::time::Duration,
) -> Result<u32, String> {
    let image = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    stop_managed_process_in_dir(data_dir, &image);
    // Without this, a foreign listener on the port would satisfy the readiness probe below.
    let free_deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while !port_is_free(host, port) {
        if std::time::Instant::now() >= free_deadline {
            return Err(format!(
                "port {port} on {host} is already in use by another process"
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let cfg = DaemonConfig {
        host: host.to_string(),
        port,
        auth_token,
    };
    let token_file = persist_managed_config(data_dir, &cfg)?;
    let args = serve_args(host, port, token_file.as_deref());

    std::fs::create_dir_all(data_dir).map_err(|e| format!("create data dir: {e}"))?;
    let log_path = serve_log_path(data_dir);
    let stdout_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .map_err(|e| format!("open {}: {e}", log_path.display()))?;
    let stderr_file = stdout_file
        .try_clone()
        .map_err(|e| format!("clone log handle: {e}"))?;

    let mut cmd = std::process::Command::new(exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", exe.display()))?;
    let pid = child.id();
    let pid_path = daemon_pid_path(data_dir);
    std::fs::write(&pid_path, pid.to_string()).map_err(|e| format!("write daemon.pid: {e}"))?;

    let addr = format!("{}:{port}", probe_host(host));
    let deadline = std::time::Instant::now() + ready_timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let _ = std::fs::remove_file(&pid_path);
            let log_text = std::fs::read_to_string(&log_path).unwrap_or_default();
            let detail = log_text.trim();
            return Err(if detail.is_empty() {
                format!("xfade serve exited early ({status})")
            } else {
                format!("xfade serve exited early ({status}): {detail}")
            });
        }
        let listening = match addr.parse::<std::net::SocketAddr>() {
            Ok(sock_addr) => std::net::TcpStream::connect_timeout(
                &sock_addr,
                std::time::Duration::from_millis(100),
            )
            .is_ok(),
            Err(_) => std::net::TcpStream::connect(&addr).is_ok(),
        };
        if listening && child.try_wait().map_err(|e| e.to_string())?.is_none() {
            return Ok(pid);
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for xfade serve to listen on {addr} (see {})",
                log_path.display()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
}

/// Args for `xfade serve uninstall`.
#[cfg(test)]
pub fn uninstall_args() -> Vec<String> {
    vec!["serve".into(), "uninstall".into()]
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn format_sidecar_missing_error(path: &Path) -> String {
    format!(
        "xfade sidecar not found at {} (rebuild with `bash crates/gui/build-sidecar.sh` or reinstall Xfade.app)",
        path.display()
    )
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn format_sidecar_spawn_error(path: Option<&Path>, err: &str) -> String {
    match path {
        Some(p) => format!("failed to spawn xfade sidecar at {}: {err}", p.display()),
        None => format!("failed to spawn xfade sidecar: {err}"),
    }
}

#[cfg(not(target_os = "windows"))]
fn expected_sidecar_path() -> Option<PathBuf> {
    xfade_core::daemon_spawner::daemon_exe().ok().or_else(|| {
        let exe = std::env::current_exe().ok()?;
        let exe_dir = exe.parent()?;
        let base_dir = if exe_dir.ends_with("deps") {
            exe_dir.parent().unwrap_or(exe_dir)
        } else {
            exe_dir
        };
        Some(base_dir.join("xfade"))
    })
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn check_sidecar_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        Ok(())
    } else {
        Err(format_sidecar_missing_error(path))
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn format_sidecar_error(code: Option<i32>, stderr: &[u8], stdout: &[u8]) -> String {
    let err_text = String::from_utf8_lossy(stderr).trim().to_string();
    let detail = if !err_text.is_empty() {
        err_text
    } else {
        String::from_utf8_lossy(stdout).trim().to_string()
    };
    if detail.is_empty() {
        format!("xfade serve install failed (exit {code:?})")
    } else {
        format!("xfade serve install failed (exit {code:?}): {detail}")
    }
}

/// Wait until the daemon's listening port is released, up to `timeout`.
///
/// Probes by *binding* the port: binding succeeds only when nothing else holds
/// it, which is what "released" means. A `connect`-based probe (the previous
/// implementation) is unreliable on Windows, where connecting to a listening
/// socket whose accept backlog has not drained can time out and be mistaken for
/// "released".
pub async fn wait_for_port_release(
    host: &str,
    port: u16,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let probe = format!("{}:{port}", probe_host(host));
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if tokio::net::TcpListener::bind(&probe).await.is_ok() {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for {probe} to be released after stopping daemon"
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Start the daemon:
/// - macOS/Linux: runs `xfade serve install` via sidecar (launchd/systemd).
/// - Windows: spawns the bundled `xfade.exe serve` directly with `CREATE_NO_WINDOW`,
///   writing `daemon.json`, `auth_token`, and `daemon.pid`.
pub async fn start(
    app: &AppHandle,
    host: String,
    port: u16,
    auth_token: Option<String>,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _ = app;
        let exe = xfade_core::daemon_spawner::daemon_exe().map_err(|e| e.to_string())?;
        let dd =
            resolve_data_dir().ok_or_else(|| "unable to resolve xfade data dir".to_string())?;
        tokio::task::spawn_blocking(move || {
            spawn_managed_process_in_dir(
                &exe,
                &dd,
                &host,
                port,
                auth_token,
                std::time::Duration::from_secs(3),
            )
            .map(|_| ())
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let sidecar_path = expected_sidecar_path();
        if let Some(ref p) = sidecar_path {
            check_sidecar_exists(p)?;
        }
        let args = install_args(&host, port, auth_token);
        let output = app
            .shell()
            .sidecar("xfade")
            .map_err(|e| format_sidecar_spawn_error(sidecar_path.as_deref(), &e.to_string()))?
            .args(&args)
            .output()
            .await
            .map_err(|e| format_sidecar_spawn_error(sidecar_path.as_deref(), &e.to_string()))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format_sidecar_error(
                output.status.code(),
                &output.stderr,
                &output.stdout,
            ))
        }
    }
}

/// Stop the directly-supervised proxy; errors if an xfade proxy we did not start still
/// holds the configured port, so Stop never silently leaves it running.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn stop_managed_in_dir(data_dir: &Path, expected_image: &str) -> Result<(), String> {
    if stop_managed_process_in_dir(data_dir, expected_image) {
        return Ok(());
    }
    let port = config_in_dir(data_dir).map_or(24860, |c| c.port);
    if xfade_core::daemon_spawner::probe_health(port, std::time::Duration::from_millis(300))
        == xfade_core::daemon_spawner::ProbeResult::Healthy
    {
        return Err(format!(
            "the proxy on port {port} was not started by Xfade; stop it where it was launched \
             (e.g. the terminal running `xfade serve`)"
        ));
    }
    Ok(())
}

/// True for an executable inside a macOS app bundle (`*.app/Contents/MacOS/<exe>`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn in_app_bundle(p: &Path) -> bool {
    p.parent().is_some_and(|dir| {
        dir.ends_with("Contents/MacOS")
            && dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::extension)
                .is_some_and(|e| e == "app")
    })
}

/// Whether a LaunchAgent pointing at `registered` should be re-pointed at `current`.
/// Only relinks from one app-bundle sidecar to another (e.g. `xfade-gui.app` -> `Xfade.app`)
/// or away from a deleted binary; never hijacks a CLI install or points at a dev build.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn should_relink_launch_agent(registered: &Path, current: &Path) -> bool {
    if !current.exists() || !in_app_bundle(current) {
        return false;
    }
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if canon(registered) == canon(current) {
        return false;
    }
    !registered.exists() || in_app_bundle(registered)
}

/// Re-point a stale LaunchAgent at this app's sidecar. A running daemon is reinstalled
/// (reloaded); a stopped one only gets its plist rewritten so it is not started here.
#[cfg(target_os = "macos")]
pub async fn repair_stale_launch_agent(app: &AppHandle) -> Result<bool, String> {
    let Ok(current) = xfade_core::daemon_spawner::daemon_exe() else {
        return Ok(false);
    };
    let home = xfade_core::paths::AppPaths::try_from_env()
        .map_err(|e| e.to_string())?
        .home_dir;
    let Some(registered) = daemon::plist_program(&home) else {
        return Ok(false);
    };
    if !should_relink_launch_agent(Path::new(&registered), &current) {
        return Ok(false);
    }
    let Some(cfg) = tokio::task::spawn_blocking(config).await.ok().flatten() else {
        return Ok(false);
    };
    if status_from_config().await.running {
        start(app, cfg.host, cfg.port, cfg.auth_token).await?;
    } else {
        let exe = current.display().to_string();
        tokio::task::spawn_blocking(move || daemon::write_plist(&exe, &cfg, &home))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

/// Stop the daemon without deleting `daemon.json`, preserving host/port/auth_token.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn stop_in_home(home: &Path) -> Result<(), String> {
    daemon::unload_job(home).map_err(|e| e.to_string())
}

/// Stop the daemon without uninstalling `daemon.json`.
pub async fn stop() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let dd =
            resolve_data_dir().ok_or_else(|| "unable to resolve xfade data dir".to_string())?;
        tokio::task::spawn_blocking(move || stop_managed_in_dir(&dd, &managed_image_name()))
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = xfade_core::paths::AppPaths::try_from_env()
            .map_err(|e| e.to_string())?
            .home_dir;
        tokio::task::spawn_blocking(move || stop_in_home(&home))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Restart the managed daemon with the current `daemon.json` config (or defaults).
/// Propagates stop errors and waits for the listening port to close before starting.
pub async fn restart(app: &AppHandle) -> Result<(), String> {
    let cfg = tokio::task::spawn_blocking(config).await.ok().flatten();
    let (host, port, auth_token) = cfg
        .map(|c| (c.host, c.port, c.auth_token))
        .unwrap_or_else(|| ("127.0.0.1".into(), 24860, None));
    stop().await?;
    wait_for_port_release(&host, port, std::time::Duration::from_secs(3)).await?;
    start(app, host, port, auth_token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use xfade_core::proxy::ProxyService;
    use xfade_core::store::secrets::MockStore;
    use xfade_core::Core;

    #[tokio::test]
    async fn status_queries_running_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            ProxyService::new(core)
                .with_host_port("127.0.0.1", port)
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let s = status("127.0.0.1", port, None).await;
        assert!(s.running);
        assert_eq!(s.port, Some(port));
        tx.send(()).unwrap();
        h.await.unwrap().unwrap();
    }

    #[test]
    fn config_reads_daemon_json() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dd = daemon::data_dir(&home);
        daemon::write(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: Some("t".into()),
            },
        )
        .unwrap();
        let cfg = config_in_dir(&dd).expect("config should read");
        assert_eq!(cfg.port, 24860);
        assert_eq!(cfg.auth_token.as_deref(), Some("t"));
    }

    #[test]
    fn install_args_shape() {
        let with_tok = install_args("127.0.0.1", 24860, Some("t".into()));
        assert_eq!(
            with_tok,
            vec![
                "serve",
                "install",
                "--host",
                "127.0.0.1",
                "--port",
                "24860",
                "--auth-token",
                "t"
            ]
        );
        let no_tok = install_args("127.0.0.1", 9000, None);
        assert_eq!(
            no_tok,
            vec!["serve", "install", "--host", "127.0.0.1", "--port", "9000"]
        );
    }

    #[test]
    fn uninstall_args_shape() {
        assert_eq!(uninstall_args(), vec!["serve", "uninstall"]);
    }

    #[test]
    fn proxy_status_unmanaged_fallback_sets_managed_false() {
        let s = unmanaged_status("127.0.0.1", 24860, false, vec![]);
        assert!(s.running);
        assert!(!s.managed);
        assert_eq!(s.port, Some(24860));
        assert_eq!(s.host.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn stop_in_dir_preserves_daemon_json() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dd = daemon::data_dir(&home);
        daemon::write(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: Some("tok".into()),
            },
        )
        .unwrap();
        stop_in_home(&home).unwrap();
        assert!(daemon::read(&dd).is_some());
    }

    #[tokio::test]
    async fn status_distinguishes_401_auth_mismatch_from_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            ProxyService::new(core)
                .with_host_port("127.0.0.1", port)
                .with_auth_token(Some("expected-secret".into()))
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let wrong = status("127.0.0.1", port, Some("wrong-secret")).await;
        assert!(wrong.running, "401 must report running=true, not stopped");
        assert!(wrong.auth_error, "401 must set auth_error=true");
        assert!(wrong.auth_enabled);
        assert_eq!(wrong.port, Some(port));

        let missing = status("127.0.0.1", port, None).await;
        assert!(missing.running);
        assert!(missing.auth_error);

        let ok = status("127.0.0.1", port, Some("expected-secret")).await;
        assert!(ok.running);
        assert!(!ok.auth_error);
        assert!(ok.auth_enabled);

        tx.send(()).unwrap();
        h.await.unwrap().unwrap();
    }

    #[test]
    fn format_sidecar_error_prefers_stderr_then_stdout() {
        assert_eq!(
            format_sidecar_error(Some(1), b"permission denied\n", b"ignored"),
            "xfade serve install failed (exit Some(1)): permission denied"
        );
        assert_eq!(
            format_sidecar_error(Some(2), b"   \n", b"stdout details\n"),
            "xfade serve install failed (exit Some(2)): stdout details"
        );
        assert_eq!(
            format_sidecar_error(None, b"", b""),
            "xfade serve install failed (exit None)"
        );
    }

    #[test]
    fn sidecar_missing_and_spawn_errors_include_path_context() {
        let missing = PathBuf::from("/tmp/missing-xfade-app/Contents/MacOS/xfade");
        let err = check_sidecar_exists(&missing).unwrap_err();
        assert!(err.contains(&missing.display().to_string()), "got: {err}");
        assert!(err.contains("xfade sidecar not found"), "got: {err}");
        assert!(err.contains("build-sidecar.sh"), "got: {err}");

        let spawn_err =
            format_sidecar_spawn_error(Some(&missing), "No such file or directory (os error 2)");
        assert!(
            spawn_err.contains(&missing.display().to_string()),
            "got: {spawn_err}"
        );
        assert!(
            spawn_err.contains("No such file or directory (os error 2)"),
            "got: {spawn_err}"
        );

        let no_path = format_sidecar_spawn_error(None, "boom");
        assert_eq!(no_path, "failed to spawn xfade sidecar: boom");
    }

    #[tokio::test]
    async fn wait_for_port_release_succeeds_after_drop_and_errors_when_held() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // Still bound -> times out
        let err = wait_for_port_release("127.0.0.1", port, std::time::Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.contains("timed out waiting"));

        // Drop listener asynchronously -> succeeds once released
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            drop(listener);
        });
        wait_for_port_release("127.0.0.1", port, std::time::Duration::from_secs(2))
            .await
            .unwrap();
        handle.await.unwrap();
    }

    #[test]
    fn serve_args_shape_with_and_without_token_file() {
        let tf = PathBuf::from("/tmp/auth_token");
        assert_eq!(
            serve_args("127.0.0.1", 24860, Some(&tf)),
            vec![
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                "24860",
                "--auth-token-file",
                "/tmp/auth_token",
            ]
        );
        assert_eq!(
            serve_args("127.0.0.1", 9000, None),
            vec!["serve", "--host", "127.0.0.1", "--port", "9000"]
        );
    }

    #[test]
    fn persist_managed_config_syncs_daemon_json_and_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");

        let tf = persist_managed_config(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: Some("secret-tok".into()),
            },
        )
        .unwrap()
        .expect("token file should be written");
        assert_eq!(std::fs::read_to_string(&tf).unwrap(), "secret-tok");
        assert_eq!(
            config_in_dir(&dd).unwrap().auth_token.as_deref(),
            Some("secret-tok")
        );

        let cleared = persist_managed_config(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: None,
            },
        )
        .unwrap();
        assert!(cleared.is_none());
        assert!(!tf.exists(), "clearing token must remove auth_token file");
    }

    #[test]
    fn stop_managed_process_preserves_daemon_json_and_removes_pid() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");
        persist_managed_config(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port: 24860,
                auth_token: None,
            },
        )
        .unwrap();
        std::fs::write(daemon_pid_path(&dd), "999999").unwrap();

        assert!(!stop_managed_process_in_dir(&dd, "xfade"));
        assert!(!daemon_pid_path(&dd).exists());
        assert!(daemon::read(&dd).is_some());
    }

    fn spawn_sleeper() -> (std::process::Child, &'static str) {
        #[cfg(not(target_os = "windows"))]
        let (child, image) = (
            std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .unwrap(),
            "sleep",
        );
        #[cfg(target_os = "windows")]
        let (child, image) = (
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
            "ping.exe",
        );
        (child, image)
    }

    #[test]
    fn stop_managed_process_never_kills_a_reused_pid() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");
        std::fs::create_dir_all(&dd).unwrap();
        let (mut child, _) = spawn_sleeper();
        std::fs::write(daemon_pid_path(&dd), child.id().to_string()).unwrap();

        assert!(!stop_managed_process_in_dir(&dd, "xfade-not-this"));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(
            child.try_wait().unwrap().is_none(),
            "unrelated process must survive"
        );
        assert!(!daemon_pid_path(&dd).exists(), "stale pid file is dropped");
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn stop_managed_process_kills_matching_image() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");
        std::fs::create_dir_all(&dd).unwrap();
        let (mut child, image) = spawn_sleeper();
        std::fs::write(daemon_pid_path(&dd), child.id().to_string()).unwrap();

        assert!(stop_managed_process_in_dir(&dd, image));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while child.try_wait().unwrap().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "process was not terminated"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_managed_reports_untracked_proxy_on_port() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            Arc::new(MockStore::default()),
        )
        .unwrap();
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            ProxyService::new(core)
                .with_host_port("127.0.0.1", port)
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let dd = dir.path().join("cfg");
        persist_managed_config(
            &dd,
            &DaemonConfig {
                host: "127.0.0.1".into(),
                port,
                auth_token: None,
            },
        )
        .unwrap();
        let err = tokio::task::spawn_blocking(move || stop_managed_in_dir(&dd, "xfade"))
            .await
            .unwrap()
            .unwrap_err();
        assert!(err.contains("not started by Xfade"), "got: {err}");

        tx.send(()).unwrap();
        h.await.unwrap().unwrap();
    }

    #[test]
    fn spawn_managed_process_refuses_occupied_port() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let marker = dir.path().join("ran");

        #[cfg(not(target_os = "windows"))]
        let fake_exe = {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.path().join("fake-xfade.sh");
            std::fs::write(
                &p,
                format!("#!/bin/sh\ntouch '{}'\nsleep 5\n", marker.display()),
            )
            .unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        #[cfg(target_os = "windows")]
        let fake_exe = {
            let p = dir.path().join("fake-xfade.cmd");
            std::fs::write(
                &p,
                format!("@echo off\r\ntype nul > \"{}\"\r\n", marker.display()),
            )
            .unwrap();
            p
        };

        let err = spawn_managed_process_in_dir(
            &fake_exe,
            &dd,
            "127.0.0.1",
            port,
            None,
            std::time::Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(err.contains("already in use"), "got: {err}");
        assert!(!marker.exists(), "must not spawn when the port is taken");
        assert!(!daemon_pid_path(&dd).exists());
        drop(listener);
    }

    #[test]
    fn relink_launch_agent_only_between_app_bundles() {
        let dir = tempfile::tempdir().unwrap();
        let mk = |rel: &str| {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "").unwrap();
            p
        };
        let new_app = mk("Applications/Xfade.app/Contents/MacOS/xfade");
        let old_app = mk("Applications/xfade-gui.app/Contents/MacOS/xfade");
        let cli = mk("opt/homebrew/bin/xfade");
        let dev = mk("target/debug/xfade");
        let gone = dir.path().join("Gone.app/Contents/MacOS/xfade");

        assert!(should_relink_launch_agent(&old_app, &new_app));
        assert!(should_relink_launch_agent(&gone, &new_app));
        assert!(!should_relink_launch_agent(&new_app, &new_app));
        assert!(!should_relink_launch_agent(&cli, &new_app));
        assert!(!should_relink_launch_agent(&old_app, &dev));
        assert!(!should_relink_launch_agent(&old_app, &gone));
    }

    #[test]
    fn spawn_managed_process_reports_early_exit_log_and_cleans_pid() {
        let dir = tempfile::tempdir().unwrap();
        let dd = dir.path().join("data");

        #[cfg(not(target_os = "windows"))]
        let fake_exe = {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.path().join("fake-xfade.sh");
            std::fs::write(&p, "#!/bin/sh\necho 'simulated bind failure' >&2\nexit 1\n").unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        };
        #[cfg(target_os = "windows")]
        let fake_exe = {
            let p = dir.path().join("fake-xfade.cmd");
            std::fs::write(
                &p,
                "@echo off\r\necho simulated bind failure 1>&2\r\nexit /b 1\r\n",
            )
            .unwrap();
            p
        };

        let err = spawn_managed_process_in_dir(
            &fake_exe,
            &dd,
            "127.0.0.1",
            63991,
            None,
            std::time::Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(
            err.contains("simulated bind failure"),
            "expected stderr in error, got: {err}"
        );
        assert!(
            !daemon_pid_path(&dd).exists(),
            "early exit must clean up daemon.pid"
        );
    }
}
