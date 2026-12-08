pub(crate) mod dispatch;
pub(crate) mod model_map;
pub(crate) mod pricing;
pub(crate) mod provider;
pub(crate) mod route;
pub(crate) mod security;
pub(crate) mod system;

use std::path::PathBuf;
use xfade_core::proxy::circuit_breaker::CircuitState;
use xfade_core::{Core, CoreError, Provider, ToolKind};

pub(crate) fn build_core() -> Result<Core, CoreError> {
    Core::from_env()
}

/// Resolve the user home dir (`XFADE_HOME` -> `HOME` -> platform home / `USERPROFILE`).
pub(crate) fn home_dir() -> Result<PathBuf, CoreError> {
    Ok(xfade_core::paths::AppPaths::try_from_env()?.home_dir)
}

/// Resolve the self data dir (`XFADE_DATA_DIR`, defaulting to `~/.config/xfade`).
pub(crate) fn data_dir() -> Result<PathBuf, CoreError> {
    Ok(xfade_core::paths::AppPaths::try_from_env()?.data_dir)
}

/// Choose a default tool for the TUI: the first tool that has providers, else claude.
pub(crate) fn resolve_tui_tool(core: &Core) -> Result<ToolKind, CoreError> {
    for t in ToolKind::ALL {
        if !core.list(Some(t))?.is_empty() {
            return Ok(t);
        }
    }
    Ok(ToolKind::ClaudeCode)
}

/// Parse `<N>d` into an RFC3339 timestamp prefix (now - N days).
pub(crate) fn parse_since(s: &str) -> Result<String, CoreError> {
    let s = s.trim();
    let days = if let Some(rest) = s.strip_suffix('d') {
        rest.parse::<u64>().map_err(|_| CoreError::ConfigParse {
            path: String::new(),
            msg: format!("invalid --since {s:?}; expected <N>d, e.g. 7d"),
        })?
    } else {
        return Err(CoreError::ConfigParse {
            path: String::new(),
            msg: format!("--since only supports <N>d (e.g. 7d); got {s:?}"),
        });
    };
    let now = time::OffsetDateTime::now_utc() - time::Duration::days(days as i64);
    now.format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| CoreError::ConfigParse {
            path: "time".into(),
            msg: e.to_string(),
        })
}

pub(crate) fn copy_to_clipboard(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let mut child = Command::new("pbcopy").stdin(Stdio::piped()).spawn()?;

    #[cfg(target_os = "windows")]
    let mut child = Command::new("clip").stdin(Stdio::piped()).spawn()?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut child = {
        if let Ok(c) = Command::new("wl-copy").stdin(Stdio::piped()).spawn() {
            c
        } else if let Ok(c) = Command::new("xclip")
            .args(["-selection", "clipboard"])
            .stdin(Stdio::piped())
            .spawn()
        {
            c
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "neither 'wl-copy' nor 'xclip' found",
            ));
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "clipboard command exited with status {status}"
        )))
    }
}

pub(crate) fn format_circuit_badge(state: CircuitState, cooldown: Option<u64>) -> String {
    use crossterm::style::Stylize;
    match state {
        CircuitState::Closed => format!("{}", "[closed]".green()),
        CircuitState::HalfOpen => format!("{}", "[HALF-OPEN]".yellow()),
        CircuitState::Open => {
            if let Some(secs) = cooldown {
                format!("{}", format!("[OPEN (cooldown: {secs}s)]").red())
            } else {
                format!("{}", "[OPEN]".red())
            }
        }
    }
}

/// When use/rm/edit omit --tool: search the whole DB for a provider with that name;
/// one match → use it; multiple → error prompting for --tool; zero → ProviderNotFound.
pub(crate) fn resolve_tool(
    core: &Core,
    name: &str,
    tool: Option<ToolKind>,
) -> Result<ToolKind, CoreError> {
    if let Some(t) = tool {
        return Ok(t);
    }
    let matches: Vec<ToolKind> = core
        .list(None)?
        .into_iter()
        .filter(|p| p.id == name)
        .map(|p| p.tool)
        .collect();
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(CoreError::ProviderNotFound(name.into())),
        _ => Err(CoreError::ConfigParse {
            path: String::new(),
            msg: format!("'{name}' exists in multiple tools {matches:?}; pass --tool"),
        }),
    }
}

pub(crate) fn print_table(list: &[Provider]) {
    for p in list {
        let mark = if p.is_active { "*" } else { " " };
        println!(
            "{} {:<10} {:<16} {:<10} {}",
            mark,
            p.tool.as_str(),
            p.id,
            p.protocol.as_str(),
            p.base_url.as_deref().unwrap_or("(official)")
        );
    }
}
