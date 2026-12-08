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

/// OIDC issuer of the GitHub Actions identity that signs release manifests.
const COSIGN_OIDC_ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Sigstore certificate identity of the workflow run that published `tag`
/// (must match `release.yml`; see also `scripts/verify-release.sh`).
pub(crate) fn cosign_identity(tag: &str) -> String {
    format!(
        "https://github.com/xfade-dev/xfade/.github/workflows/release.yml@refs/tags/v{}",
        tag.trim_start_matches('v')
    )
}

/// `cosign verify-blob` arguments that pin both signer identity and issuer.
pub(crate) fn cosign_verify_args(
    identity: &str,
    bundle: &std::path::Path,
    blob: &std::path::Path,
) -> Vec<String> {
    vec![
        "verify-blob".into(),
        "--bundle".into(),
        bundle.display().to_string(),
        "--certificate-identity".into(),
        identity.into(),
        "--certificate-oidc-issuer".into(),
        COSIGN_OIDC_ISSUER.into(),
        blob.display().to_string(),
    ]
}

/// What to do about the Sigstore signature of `SHA256SUMS`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SignaturePolicy {
    /// `cosign` is available: verify, and abort on failure.
    Verify,
    /// `cosign` is missing and not required: continue on SHA-256 alone, with a notice.
    SkipWithNotice,
    /// `cosign` is missing but `XFADE_REQUIRE_SIGNATURE=1`: abort.
    Fail,
}

pub(crate) fn signature_policy(cosign_found: bool, require: bool) -> SignaturePolicy {
    match (cosign_found, require) {
        (true, _) => SignaturePolicy::Verify,
        (false, false) => SignaturePolicy::SkipWithNotice,
        (false, true) => SignaturePolicy::Fail,
    }
}

fn find_in_path(program: &str) -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let candidates: &[String] = if cfg!(windows) && !program.ends_with(".exe") {
        &[format!("{program}.exe"), program.to_string()]
    } else {
        &[program.to_string()]
    };
    std::env::split_paths(&paths)
        .flat_map(|dir| candidates.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Release archive filename matching `.github/workflows/release.yml`
/// (`.zip` on Windows targets, `.tar.gz` everywhere else).
pub(crate) fn release_asset_name(target: &str) -> String {
    if target.contains("windows") {
        format!("xfade-{target}.zip")
    } else {
        format!("xfade-{target}.tar.gz")
    }
}

/// Verify the Sigstore signature over the downloaded `SHA256SUMS` so that a
/// compromised release page cannot pair a tampered binary with a matching
/// checksum. Uses the `cosign` CLI (keyless; no sigstore stack is linked in).
async fn verify_sums_signature(
    client: &reqwest::Client,
    release: &serde_json::Value,
    tag: &str,
    sums: &str,
) -> Result<(), CoreError> {
    let require = std::env::var("XFADE_REQUIRE_SIGNATURE").is_ok_and(|v| v == "1");
    let cosign = find_in_path("cosign");
    match signature_policy(cosign.is_some(), require) {
        SignaturePolicy::SkipWithNotice => {
            eprintln!(
                "xfade: note: `cosign` not found; verified SHA-256 only. Install cosign to also \
                 verify the release's Sigstore signature (or set XFADE_REQUIRE_SIGNATURE=1 to \
                 make that mandatory)"
            );
            return Ok(());
        }
        SignaturePolicy::Fail => {
            return Err(CoreError::Proxy(
                "XFADE_REQUIRE_SIGNATURE=1 but `cosign` is not installed; refusing to update"
                    .into(),
            ));
        }
        SignaturePolicy::Verify => {}
    }
    let cosign = cosign.expect("policy Verify implies cosign was found");

    let bundle_url = release
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter().find(|a| {
                a.get("name").and_then(|n| n.as_str()) == Some("SHA256SUMS.sigstore.json")
            })
        })
        .and_then(|a| a.get("browser_download_url").and_then(|u| u.as_str()))
        .ok_or_else(|| {
            CoreError::Proxy(format!(
                "release {tag} has no SHA256SUMS.sigstore.json; refusing to install an unsigned release"
            ))
        })?;
    let bundle = client
        .get(bundle_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| CoreError::Proxy(format!("download signature bundle: {e}")))?
        .bytes()
        .await
        .map_err(|e| CoreError::Proxy(format!("download signature bundle: {e}")))?;

    let dir = std::env::temp_dir().join(format!("xfade-sig-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let result = (|| {
        let sums_path = dir.join("SHA256SUMS");
        let bundle_path = dir.join("SHA256SUMS.sigstore.json");
        std::fs::write(&sums_path, sums)?;
        std::fs::write(&bundle_path, &bundle)?;
        let out = std::process::Command::new(&cosign)
            .args(cosign_verify_args(
                &cosign_identity(tag),
                &bundle_path,
                &sums_path,
            ))
            .output()
            .map_err(|e| CoreError::Proxy(format!("run cosign: {e}")))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(CoreError::Proxy(format!(
                "Sigstore signature verification FAILED for release {tag}; aborting update: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    println!("xfade: Sigstore signature verified");
    Ok(())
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
    let asset = release_asset_name(&target);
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
        verify_sums_signature(&client, &resp, tag, &sums).await?;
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
        let is_zip = asset.ends_with(".zip");
        let archive = tmp.join(if is_zip { "xfade.zip" } else { "xfade.tar.gz" });
        std::fs::write(&archive, &bytes)?;
        let extract_flag = if is_zip { "-xf" } else { "-xzf" };
        let out = std::process::Command::new("tar")
            .args([
                extract_flag,
                archive.to_str().unwrap_or(""),
                "-C",
                tmp.to_str().unwrap_or(""),
            ])
            .status()
            .map_err(|e| CoreError::Proxy(format!("run tar: {e}")))?;
        if !out.success() {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(CoreError::Proxy("archive extraction failed".into()));
        }

        let new_bin = tmp.join(if cfg!(windows) { "xfade.exe" } else { "xfade" });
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
        std::fs::copy(&new_bin, &staged).map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp);
            replace_err(e)
        })?;
        #[cfg(windows)]
        {
            // Windows locks a running .exe against direct overwrite, so move it
            // aside before renaming the staged replacement into place.
            let old_exe = current_exe.with_extension("exe.old");
            let _ = std::fs::remove_file(&old_exe);
            std::fs::rename(&current_exe, &old_exe).map_err(|e| {
                let _ = std::fs::remove_file(&staged);
                let _ = std::fs::remove_dir_all(&tmp);
                replace_err(e)
            })?;
            if let Err(e) = std::fs::rename(&staged, &current_exe) {
                let _ = std::fs::rename(&old_exe, &current_exe);
                let _ = std::fs::remove_file(&staged);
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(replace_err(e));
            }
        }
        #[cfg(not(windows))]
        {
            std::fs::rename(&staged, &current_exe).map_err(|e| {
                let _ = std::fs::remove_file(&staged);
                let _ = std::fs::remove_dir_all(&tmp);
                replace_err(e)
            })?;
        }
        let _ = std::fs::remove_dir_all(&tmp);
        println!("xfade: updated to {tag}");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_asset_name_uses_zip_on_windows_and_tarball_elsewhere() {
        assert_eq!(
            release_asset_name("x86_64-pc-windows-msvc"),
            "xfade-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(
            release_asset_name("aarch64-apple-darwin"),
            "xfade-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            release_asset_name("x86_64-unknown-linux-gnu"),
            "xfade-x86_64-unknown-linux-gnu.tar.gz"
        );
    }
}
