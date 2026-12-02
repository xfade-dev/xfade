use xfade_core::CoreError;

/// Build the host target triple matching the release asset names.
pub(crate) fn host_target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "apple-darwin",
        "linux" => "unknown-linux-gnu",
        "windows" => "pc-windows-msvc",
        other => other,
    };
    format!("{}-{os}", std::env::consts::ARCH)
}

/// Lowercase hex SHA-256 of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Find `asset`'s digest in a `sha256sum`-style listing (`<hex>  <name>`,
/// optionally `<hex> *<name>`).
pub(crate) fn expected_sha256(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut it = line.split_whitespace();
        let hash = it.next()?;
        let name = it.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// Whether `exe` is managed by Homebrew rather than a self-updateable install.
/// Homebrew installs are symlinks into `<prefix>/Cellar/...`; replacing them in
/// place breaks `brew`'s view of the package, so `self-update` must refuse.
pub(crate) fn is_homebrew_install(exe: &std::path::Path) -> bool {
    let raw = exe.to_string_lossy();
    if raw.starts_with("/opt/homebrew/") || raw.starts_with("/usr/local/") {
        return true;
    }
    // Resolve the symlink target (e.g. /opt/homebrew/bin/xfade -> .../Cellar/...).
    exe.canonicalize()
        .map(|c| c.to_string_lossy().contains("/Cellar/"))
        .unwrap_or(false)
}

/// Update xfade to the latest GitHub release: query the latest tag, download the
/// matching platform asset, extract it with system `tar`, and swap the running binary.
pub(crate) fn self_update() -> Result<(), CoreError> {
    // A Homebrew-managed binary must be upgraded through brew, not overwritten
    // in place; doing so breaks the Cellar link and leaves the package stale.
    if let Ok(exe) = std::env::current_exe() {
        if is_homebrew_install(&exe) {
            return Err(CoreError::Proxy(format!(
                "{} is managed by Homebrew; run `brew update && brew upgrade xfade` instead of self-update",
                exe.display()
            )));
        }
    }

    let target = host_target();
    let asset = format!("xfade-{target}.tar.gz");
    let current = env!("CARGO_PKG_VERSION");

    let rt = tokio::runtime::Runtime::new()
        .map_err(|e| CoreError::Proxy(format!("create tokio runtime: {e}")))?;
    rt.block_on(async {
        let client = reqwest::Client::new();
        let resp: serde_json::Value = client
            .get("https://api.github.com/repos/xfade-dev/xfade/releases/latest")
            .header("User-Agent", "xfade-self-update")
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| CoreError::Proxy(format!("query latest release: {e}")))?
            .json()
            .await
            .map_err(|e| CoreError::Proxy(format!("parse release: {e}")))?;

        if let Some(msg) = resp.get("message").and_then(|m| m.as_str()) {
            return Err(CoreError::Proxy(format!("GitHub API: {msg}")));
        }
        let tag = resp
            .get("tag_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim_start_matches('v');
        if tag == current {
            println!("xfade {current} is already the latest version");
            return Ok(());
        }

        let url = resp
            .get("assets")
            .and_then(|v| v.as_array())
            .and_then(|a| {
                a.iter()
                    .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(asset.as_str()))
            })
            .and_then(|a| a.get("browser_download_url").and_then(|u| u.as_str()))
            .ok_or_else(|| CoreError::Proxy(format!("no asset '{asset}' in release {tag}")))?
            .to_string();

        // Fail closed: the release must publish SHA256SUMS listing this asset.
        let sums_url = resp
            .get("assets")
            .and_then(|v| v.as_array())
            .and_then(|a| {
                a.iter()
                    .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("SHA256SUMS"))
            })
            .and_then(|a| a.get("browser_download_url").and_then(|u| u.as_str()))
            .ok_or_else(|| {
                CoreError::Proxy(format!(
                    "release {tag} has no SHA256SUMS; refusing to install an unverified binary"
                ))
            })?
            .to_string();
        let sums = client
            .get(&sums_url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| CoreError::Proxy(format!("download SHA256SUMS: {e}")))?
            .text()
            .await
            .map_err(|e| CoreError::Proxy(format!("download SHA256SUMS: {e}")))?;
        let expected = expected_sha256(&sums, &asset).ok_or_else(|| {
            CoreError::Proxy(format!(
                "'{asset}' is not listed in SHA256SUMS; refusing to install"
            ))
        })?;

        println!("xfade: updating {current} -> {tag} ({asset})");
        let bytes = client
            .get(&url)
            .send()
            .await
            .map_err(|e| CoreError::Proxy(format!("download: {e}")))?
            .bytes()
            .await
            .map_err(|e| CoreError::Proxy(format!("download: {e}")))?;

        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(CoreError::Proxy(format!(
                "checksum mismatch for {asset}: expected {expected}, got {actual}; aborting update"
            )));
        }
        println!("xfade: checksum verified");

        let tmp = std::env::temp_dir().join(format!("xfade-update-{}", std::process::id()));
        std::fs::create_dir_all(&tmp)?;
        let tarball = tmp.join("xfade.tar.gz");
        std::fs::write(&tarball, &bytes)?;
        let out = std::process::Command::new("tar")
            .args([
                "-xzf",
                tarball.to_str().unwrap_or(""),
                "-C",
                tmp.to_str().unwrap_or(""),
            ])
            .status()
            .map_err(|e| CoreError::Proxy(format!("run tar: {e}")))?;
        if !out.success() {
            return Err(CoreError::Proxy("tar extraction failed".into()));
        }

        let new_bin = tmp.join("xfade");
        let current_exe =
            std::env::current_exe().map_err(|e| CoreError::Proxy(format!("current_exe: {e}")))?;
        // Atomic replace: stage in the same directory, then rename. Renaming
        // also replaces a symlink itself instead of writing through to its
        // target (e.g. a dev-directory binary linked into /usr/local/bin,
        // which a later `cargo build` would fight over).
        if std::fs::symlink_metadata(&current_exe)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            println!(
                "xfade: {} is a symlink; replacing the link itself (its target is left untouched)",
                current_exe.display()
            );
        }
        let dir = current_exe
            .parent()
            .ok_or_else(|| CoreError::Proxy("current_exe has no parent dir".into()))?;
        let staged = dir.join(format!(".xfade-update-{}", std::process::id()));
        let replace_err = |e: std::io::Error| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                CoreError::Proxy(format!(
                    "replace binary ({}): permission denied — \
                     run `sudo xfade self-update` to overwrite a system-installed binary",
                    current_exe.display()
                ))
            } else {
                CoreError::Proxy(format!("replace binary ({}): {e}", current_exe.display()))
            }
        };
        std::fs::copy(&new_bin, &staged).map_err(replace_err)?;
        std::fs::rename(&staged, &current_exe).map_err(replace_err)?;
        println!("xfade: updated to {tag}");
        Ok(())
    })
}
