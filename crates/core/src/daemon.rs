use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const LABEL: &str = "ai.xfade.serve";

/// Daemon config (host/port/auth_token), written to daemon.json on CLI install and
/// read by the status subcommand and the GUI to query /__xfade/status.
#[derive(Serialize, Deserialize)]
pub struct DaemonConfig {
    pub host: String,
    pub port: u16,
    pub auth_token: Option<String>,
}

/// Whether the current platform supports system-level daemon management (launchd / systemd).
pub fn platform_supported() -> bool {
    cfg!(target_os = "macos") || cfg!(target_os = "linux")
}

/// Return the platform name for user-facing messages.
pub fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "launchd (macOS)"
    } else if cfg!(target_os = "linux") {
        "systemd (Linux)"
    } else {
        "unsupported"
    }
}

pub fn daemon_json_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daemon.json")
}

/// Read daemon.json; returns None if missing or unparsable.
pub fn read(data_dir: &Path) -> Option<DaemonConfig> {
    serde_json::from_str(&std::fs::read_to_string(daemon_json_path(data_dir)).ok()?).ok()
}

/// Owner-only file holding the proxy auth token. The service manager's unit
/// passes `--auth-token-file <this>` so the token never appears in process
/// arguments (visible to every local user via `ps`) or in the plist/unit file.
pub fn token_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("auth_token")
}

/// PID of a directly-supervised `xfade serve` (platforms without launchd/systemd).
pub fn pid_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daemon.pid")
}

/// Executable path registered in the launchd plist's `ProgramArguments`, if any.
pub fn plist_program(home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(plist_path(home)).ok()?;
    let after = text.split_once("<key>ProgramArguments</key>")?.1;
    let after = after.split_once("<string>")?.1;
    let raw = after.split_once("</string>")?.0;
    Some(xml_unescape(raw))
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Persist (or remove) the token file for `cfg`; returns its path when a token is set.
fn sync_token_file(data_dir: &Path, cfg: &DaemonConfig) -> Result<Option<PathBuf>> {
    let path = token_file_path(data_dir);
    match cfg.auth_token.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => {
            crate::fsutil::write_private(&path, t.as_bytes())?;
            Ok(Some(path))
        }
        None => {
            let _ = std::fs::remove_file(&path);
            Ok(None)
        }
    }
}

pub fn write(data_dir: &Path, cfg: &DaemonConfig) -> Result<()> {
    // daemon.json can hold the proxy auth token: owner-only.
    let json = serde_json::to_string(cfg)?;
    crate::fsutil::write_private(&daemon_json_path(data_dir), json.as_bytes())?;
    Ok(())
}

pub fn launch_agents_dir(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
}

pub fn plist_path(home: &Path) -> PathBuf {
    launch_agents_dir(home).join(format!("{LABEL}.plist"))
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Linux systemd user unit path rooted under `home` (honoring `XDG_CONFIG_HOME`
/// only when `home` matches the active user's home directory, so isolated tests
/// never touch the host's `~/.config/systemd/user`).
pub fn systemd_unit_path(home: &Path) -> PathBuf {
    systemd_unit_path_with(home, dirs::home_dir().as_deref(), |k| std::env::var_os(k))
}

fn systemd_unit_path_with<F>(home: &Path, real_home: Option<&Path>, mut get_env: F) -> PathBuf
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    let use_xdg = real_home.is_some_and(|rh| same_canonical_path(home, rh));
    let dir = if use_xdg {
        get_env("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
    } else {
        home.join(".config")
    };
    dir.join("systemd/user").join(format!("{LABEL}.service"))
}

pub fn data_dir(home: &Path) -> PathBuf {
    home.join(".config/xfade")
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn systemd_quote_arg(s: &str) -> String {
    let needs_quote = s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '$' | '%'));
    if !needs_quote {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("$$"),
            '%' => out.push_str("%%"),
            '\n' | '\r' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Write the macOS launchd plist (ProgramArguments points at exe) + daemon.json.
/// Returns the written plist path for use by load/unload.
pub fn write_plist(exe: &str, cfg: &DaemonConfig, home: &Path) -> Result<PathBuf> {
    let dd = data_dir(home);
    std::fs::create_dir_all(launch_agents_dir(home))?;
    std::fs::create_dir_all(&dd)?;
    let log = xml_escape(&dd.join("serve.log").display().to_string());
    let mut plist = format!(
        "<plist version=\"1.0\"><dict>\
         <key>Label</key><string>{LABEL}</string>\
         <key>ProgramArguments</key><array>\
         <string>{exe}</string><string>serve</string>\
         <string>--host</string><string>{h}</string>\
         <string>--port</string><string>{p}</string>",
        exe = xml_escape(exe),
        h = xml_escape(&cfg.host),
        p = cfg.port
    );
    if let Some(tf) = sync_token_file(&dd, cfg)? {
        plist.push_str(&format!(
            "<string>--auth-token-file</string><string>{}</string>",
            xml_escape(&tf.display().to_string())
        ));
    }
    plist.push_str(&format!(
        "</array>\
         <key>RunAtLoad</key><true/>\
         <key>KeepAlive</key><true/>\
         <key>StandardOutPath</key><string>{log}</string>\
         <key>StandardErrorPath</key><string>{log}</string>\
         </dict></plist>"
    ));
    let pp = plist_path(home);
    crate::fsutil::write_private(&pp, plist.as_bytes())?;
    write(&dd, cfg)?;
    Ok(pp)
}

/// Write the Linux systemd user unit + daemon.json under `home`.
pub fn write_systemd_unit(exe: &str, cfg: &DaemonConfig, home: &Path) -> Result<PathBuf> {
    let dd = data_dir(home);
    std::fs::create_dir_all(&dd)?;
    let up = systemd_unit_path(home);
    let unit_dir = up
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    std::fs::create_dir_all(&unit_dir)?;
    let mut exec = format!(
        "{} serve --host {} --port {}",
        systemd_quote_arg(exe),
        systemd_quote_arg(&cfg.host),
        cfg.port
    );
    if let Some(tf) = sync_token_file(&dd, cfg)? {
        exec.push_str(&format!(
            " --auth-token-file {}",
            systemd_quote_arg(&tf.display().to_string())
        ));
    }
    let log = dd
        .join("serve.log")
        .display()
        .to_string()
        .replace(['\n', '\r'], " ")
        .replace('%', "%%");
    let unit = format!(
        "[Unit]\n\
         Description=Xfade AI Provider Proxy\n\
         After=network.target\n\n\
         [Service]\n\
         ExecStart={exec}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         StandardOutput=append:{log}\n\
         StandardError=append:{log}\n\n\
         [Install]\n\
         WantedBy=default.target\n"
    );
    crate::fsutil::write_private(&up, unit.as_bytes())?;
    write(&dd, cfg)?;
    Ok(up)
}

/// Return true only when `home` matches the active user's real home directory
/// and neither `XFADE_TEST_SKIP_LAUNCHCTL` nor `XFADE_DATA_DIR` is set.
/// Prevents tests using a temporary `HOME` from unloading, stopping, or
/// loading the real user's global `ai.xfade.serve` launchd/systemd unit.
fn should_invoke_service_manager(home: &Path) -> bool {
    should_invoke_service_manager_with(home, dirs::home_dir().as_deref(), |k| std::env::var_os(k))
}

fn should_invoke_service_manager_with<F>(
    home: &Path,
    real_home: Option<&Path>,
    mut get_env: F,
) -> bool
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    if get_env("XFADE_TEST_SKIP_LAUNCHCTL").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if get_env("XFADE_DATA_DIR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    let Some(real_home) = real_home else {
        return false;
    };
    same_canonical_path(home, real_home)
}

/// macOS: `launchctl load` the existing plist. Errors if the plist is missing (hinting to run `xfade serve install` first).
pub fn load(home: &Path) -> Result<()> {
    #[cfg(not(target_os = "macos"))]
    let _ = home;
    #[cfg(target_os = "macos")]
    {
        let p = plist_path(home);
        if !p.exists() {
            return Err(CoreError::Proxy(
                "daemon not installed; run `xfade serve install` first".into(),
            ));
        }
        if !should_invoke_service_manager(home) {
            return Ok(());
        }
        std::process::Command::new("launchctl")
            .args(["load", &p.display().to_string()])
            .status()
            .map_err(|e| CoreError::Proxy(format!("launchctl load: {e}")))?;
    }
    #[cfg(target_os = "linux")]
    {
        let p = systemd_unit_path(home);
        if !p.exists() {
            return Err(CoreError::Proxy(
                "daemon not installed; run `xfade serve install` first".into(),
            ));
        }
        if !should_invoke_service_manager(home) {
            return Ok(());
        }
        // systemctl --user daemon-reload + enable + start
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "enable", "--now", LABEL])
            .status();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err(CoreError::Proxy(
            "daemon not supported on this platform".into(),
        ))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        Ok(())
    }
}

/// Unload the running job WITHOUT removing the plist/systemd unit file.
/// Used by `install` to tear down a previously-loaded job before reloading:
/// the freshly-written plist must survive so `load` can find it. Idempotent —
/// unloading a job that was never loaded only prints a launchctl warning
/// (exit 0) and is ignored.
pub fn unload_job(home: &Path) -> Result<()> {
    if !should_invoke_service_manager(home) {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let p = plist_path(home);
        if p.exists() {
            // Best-effort teardown: a job that was never loaded (or was already
            // unloaded) makes `launchctl unload` print "Unload failed" to stderr;
            // that's the expected common case here, so silence it.
            let _ = std::process::Command::new("launchctl")
                .args(["unload", &p.display().to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "stop", LABEL])
            .status();
    }
    Ok(())
}

/// Verify that `restart()` is targeting a daemon owned by the active default
/// user config rather than an isolated test `HOME` / `XFADE_DATA_DIR`.
fn ensure_restart_ownership() -> Result<()> {
    ensure_restart_ownership_with(dirs::home_dir().as_deref(), |k| std::env::var_os(k))
}

fn ensure_restart_ownership_with<F>(real_home: Option<&Path>, mut get_env: F) -> Result<()>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    if get_env("XFADE_DATA_DIR").is_some_and(|v| !v.is_empty()) {
        return Err(CoreError::Proxy(
            "refusing to restart global daemon while XFADE_DATA_DIR is overridden".into(),
        ));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = real_home;
    #[cfg(target_os = "macos")]
    {
        let home = real_home.unwrap_or_else(|| Path::new(""));
        if !plist_path(home).exists() {
            return Err(CoreError::Proxy(format!(
                "daemon is not installed ({} does not exist); run `xfade serve install` first",
                plist_path(home).display()
            )));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let home = real_home.unwrap_or_else(|| Path::new(""));
        let unit = systemd_unit_path_with(home, real_home, &mut get_env);
        if !unit.exists() {
            return Err(CoreError::Proxy(format!(
                "daemon is not installed ({} does not exist); run `xfade serve install` first",
                unit.display()
            )));
        }
    }
    Ok(())
}

/// Restart the running daemon in place, leaving the plist/systemd unit file
/// untouched. macOS restarts via `launchctl kickstart -k` (kill + relaunch);
/// Linux restarts the systemd user unit. Used by `xfade serve restart` and the
/// version handshake so a replaced binary is actually picked up by the process.
pub fn restart() -> Result<()> {
    ensure_restart_ownership()?;
    #[cfg(target_os = "macos")]
    {
        let target = format!("gui/{}/{LABEL}", current_uid()?);
        let status = std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &target])
            .status()
            .map_err(|e| CoreError::Proxy(format!("launchctl kickstart: {e}")))?;
        if !status.success() {
            return Err(CoreError::Proxy(format!(
                "launchctl kickstart {target} exited {status}"
            )));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::process::Command::new("systemctl")
            .args(["--user", "restart", LABEL])
            .status()
            .map_err(|e| CoreError::Proxy(format!("systemctl restart: {e}")))?;
        if !status.success() {
            return Err(CoreError::Proxy(format!(
                "systemctl restart {LABEL} exited {status}"
            )));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err(CoreError::Proxy(
            "daemon not supported on this platform".into(),
        ))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        Ok(())
    }
}

/// Current user id as a string, for building the launchd `gui/<uid>/<label>` target.
#[cfg(target_os = "macos")]
fn current_uid() -> Result<String> {
    let out = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| CoreError::Proxy(format!("id -u: {e}")))?;
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if uid.is_empty() {
        return Err(CoreError::Proxy("id -u returned an empty uid".into()));
    }
    Ok(uid)
}

/// Unload the daemon and remove its plist/systemd unit file (uninstall).
pub fn unload(home: &Path) -> Result<()> {
    unload_job(home)?;
    #[cfg(target_os = "macos")]
    {
        let _ = std::fs::remove_file(plist_path(home));
    }
    #[cfg(target_os = "linux")]
    {
        if should_invoke_service_manager(home) {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "disable", LABEL])
                .status();
        }
        let _ = std::fs::remove_file(systemd_unit_path(home));
        if should_invoke_service_manager(home) {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_passes_token_via_owner_only_file_not_argv() {
        let home = tempfile::tempdir().unwrap();
        let cfg = DaemonConfig {
            host: "127.0.0.1".into(),
            port: 24860,
            auth_token: Some("s3cr3t-token".into()),
        };
        let pp = write_plist("/usr/bin/xfade", &cfg, home.path()).unwrap();
        let plist = std::fs::read_to_string(&pp).unwrap();
        assert!(!plist.contains("s3cr3t-token"), "token leaked into plist");
        assert!(plist.contains("--auth-token-file"));
        let dd = data_dir(home.path());
        let tf = token_file_path(&dd);
        assert_eq!(std::fs::read_to_string(&tf).unwrap(), "s3cr3t-token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&tf, &daemon_json_path(&dd)] {
                let m = std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
                assert_eq!(m, 0o600, "{} must be owner-only", p.display());
            }
        }
    }

    #[test]
    fn plist_program_round_trips_escaped_exe_path() {
        let home = tempfile::tempdir().unwrap();
        assert!(plist_program(home.path()).is_none());
        let cfg = DaemonConfig {
            host: "127.0.0.1".into(),
            port: 24860,
            auth_token: None,
        };
        let exe = "/Applications/R&D <x>.app/Contents/MacOS/xfade";
        write_plist(exe, &cfg, home.path()).unwrap();
        assert_eq!(plist_program(home.path()).as_deref(), Some(exe));
    }

    #[test]
    fn systemd_unit_stays_inside_isolated_home_even_when_xdg_set() {
        let home = tempfile::tempdir().unwrap();
        let real_home = tempfile::tempdir().unwrap();
        let xdg = tempfile::tempdir().unwrap();
        let isolated = systemd_unit_path_with(home.path(), Some(real_home.path()), |k| {
            (k == "XDG_CONFIG_HOME").then(|| xdg.path().as_os_str().to_os_string())
        });
        assert!(
            isolated.starts_with(home.path()),
            "isolated home must ignore outer XDG_CONFIG_HOME, got {}",
            isolated.display()
        );

        let active = systemd_unit_path_with(real_home.path(), Some(real_home.path()), |k| {
            (k == "XDG_CONFIG_HOME").then(|| xdg.path().as_os_str().to_os_string())
        });
        assert!(
            active.starts_with(xdg.path()),
            "active real_home must honor XDG_CONFIG_HOME, got {}",
            active.display()
        );

        let cfg = DaemonConfig {
            host: "127.0.0.1".into(),
            port: 24860,
            auth_token: Some("s3cr3t-token".into()),
        };
        let up = write_systemd_unit("/usr/bin/xfade", &cfg, home.path()).unwrap();
        assert!(up.starts_with(home.path()));
        let unit = std::fs::read_to_string(&up).unwrap();
        assert!(
            !unit.contains("s3cr3t-token"),
            "token leaked into systemd unit"
        );
        assert!(unit.contains("--auth-token-file"));
    }

    #[test]
    fn removing_token_removes_stale_token_file() {
        let home = tempfile::tempdir().unwrap();
        let mut cfg = DaemonConfig {
            host: "127.0.0.1".into(),
            port: 1,
            auth_token: Some("t".into()),
        };
        write_plist("/x", &cfg, home.path()).unwrap();
        cfg.auth_token = None;
        let pp = write_plist("/x", &cfg, home.path()).unwrap();
        assert!(!token_file_path(&data_dir(home.path())).exists());
        assert!(!std::fs::read_to_string(pp)
            .unwrap()
            .contains("--auth-token"));
    }

    #[test]
    fn restart_refuses_when_data_dir_overridden() {
        let home = tempfile::tempdir().unwrap();
        let err = ensure_restart_ownership_with(Some(home.path()), |k| {
            (k == "XFADE_DATA_DIR").then(|| "/tmp/xfade-isolated-test-dir".into())
        })
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("XFADE_DATA_DIR"),
            "expected XFADE_DATA_DIR guard error, got: {err}"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn restart_guides_install_when_daemon_not_installed() {
        let home = tempfile::tempdir().unwrap();
        let err = ensure_restart_ownership_with(Some(home.path()), |_| None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("daemon is not installed") && err.contains("xfade serve install"),
            "expected install guidance error, got: {err}"
        );
    }

    #[test]
    fn service_manager_skipped_for_temp_home_and_skip_env() {
        let temp_home = tempfile::tempdir().unwrap();
        let real_home = tempfile::tempdir().unwrap();
        assert!(
            !should_invoke_service_manager_with(temp_home.path(), Some(real_home.path()), |_| None),
            "temp HOME must never invoke global launchctl/systemctl"
        );

        let allowed =
            should_invoke_service_manager_with(real_home.path(), Some(real_home.path()), |k| {
                (k == "XFADE_TEST_SKIP_LAUNCHCTL").then(|| "1".into())
            });
        assert!(
            !allowed,
            "XFADE_TEST_SKIP_LAUNCHCTL=1 must disable service manager invocation"
        );

        let allowed_clean =
            should_invoke_service_manager_with(real_home.path(), Some(real_home.path()), |_| None);
        assert!(
            allowed_clean,
            "matching real_home with no skip env should allow service manager"
        );
    }
}
