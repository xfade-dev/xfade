use crate::error::{CoreError, Result};
use std::fs;
use std::path::{Path, PathBuf};

const KEEP: usize = 10;

fn split_backup_name(p: &Path) -> Option<(&str, u128)> {
    if !p.is_file() {
        return None;
    }
    let name = p.file_name()?.to_str()?;
    let (prefix, suffix) = name.rsplit_once('.')?;
    if prefix.is_empty() || suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ts: u128 = suffix.parse().ok()?;
    Some((prefix, ts))
}

fn is_backup_file(p: &Path) -> bool {
    split_backup_name(p).is_some()
}

/// Back up `path` to `backup_dir/<filename>.<nanos>`; returns Ok(None) if the source is absent.
pub fn backup_file(path: &Path, backup_dir: &Path) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    fs::create_dir_all(backup_dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = path.file_name().ok_or_else(|| CoreError::ConfigParse {
        path: path.display().to_string(),
        msg: "path has no file name".into(),
    })?;
    let mut dest_name = name.to_os_string();
    dest_name.push(format!(".{}", nanos));
    let dest = backup_dir.join(dest_name);
    // Backups of client configs may contain API keys: keep them owner-only.
    crate::fsutil::copy_private(path, &dest)?;
    rotate(backup_dir, KEEP)?;
    Ok(Some(dest))
}

/// Group backup files by original filename and delete oldest per file until `keep` remain.
fn rotate(dir: &Path, keep: usize) -> Result<()> {
    let mut groups: std::collections::HashMap<String, Vec<(u128, PathBuf)>> =
        std::collections::HashMap::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let p = entry.path();
        if let Some((prefix, ts)) = split_backup_name(&p) {
            groups.entry(prefix.to_string()).or_default().push((ts, p));
        }
    }
    for (_, mut list) in groups {
        list.sort_by_key(|(ts, _)| *ts);
        if list.len() > keep {
            let excess = list.len() - keep;
            for (_, path) in list.into_iter().take(excess) {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

pub fn restore(backup: &Path, target: &Path) -> Result<()> {
    crate::fsutil::copy_private(backup, target)?;
    Ok(())
}

/// List backups, newest → oldest.
pub fn list_backups(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_backup_file(p))
        .collect();
    entries.sort();
    entries.reverse();
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("config.json");
        std::fs::write(&src, b"v1").unwrap();
        let bak_dir = dir.path().join("backups");

        let bak = backup_file(&src, &bak_dir).unwrap().unwrap();
        std::fs::write(&src, b"v2").unwrap();
        restore(&bak, &src).unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"v1");
    }

    #[test]
    fn backup_missing_source_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let r = backup_file(&dir.path().join("nope.json"), &dir.path().join("b")).unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn rotate_keeps_latest_n() {
        let dir = tempfile::tempdir().unwrap();
        let bak_dir = dir.path().join("b");
        let src = dir.path().join("c.json");
        for i in 0..15 {
            std::fs::write(&src, format!("v{i}")).unwrap();
            backup_file(&src, &bak_dir).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(std::fs::read_dir(&bak_dir).unwrap().count(), 10);
    }

    #[test]
    fn rotate_keeps_latest_n_per_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let bak_dir = dir.path().join("b");
        let auth = dir.path().join("auth.json");
        let cfg = dir.path().join("config.toml");
        for i in 0..12 {
            std::fs::write(&auth, format!("a{i}")).unwrap();
            std::fs::write(&cfg, format!("c{i}")).unwrap();
            backup_file(&auth, &bak_dir).unwrap();
            backup_file(&cfg, &bak_dir).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let entries: Vec<String> = std::fs::read_dir(&bak_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries
                .iter()
                .filter(|n| n.starts_with("auth.json."))
                .count(),
            10
        );
        assert_eq!(
            entries
                .iter()
                .filter(|n| n.starts_with("config.toml."))
                .count(),
            10
        );
    }
}
