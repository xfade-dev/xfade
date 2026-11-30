use std::path::{Path, PathBuf};

/// Resolved filesystem directories for `xfade` configuration, data, and home.
///
/// Resolution priority:
/// 1. Explicit constructor (`AppPaths::new` / `AppPaths::with_base`)
/// 2. Environment overrides (`XFADE_CONFIG_DIR`, `XFADE_DATA_DIR`, `HOME`)
/// 3. Platform defaults (`dirs::config_dir()`, `dirs::home_dir()`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub home_dir: PathBuf,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn new(home_dir: PathBuf, config_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            home_dir,
            config_dir,
            data_dir,
        }
    }

    /// Build isolated paths rooted under `base` for tests and sandboxes.
    pub fn with_base(base: &Path) -> Self {
        let home_dir = base.join("home");
        let config_dir = base.join("config");
        let data_dir = base.join("data");
        Self {
            home_dir,
            config_dir,
            data_dir,
        }
    }

    /// Resolve paths from environment variables with `~/.config` defaults
    /// matching `Core::from_env` and `daemon::data_dir`.
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var_os(k), dirs::home_dir())
    }

    pub(crate) fn from_lookup<F>(mut get_env: F, platform_home: Option<PathBuf>) -> Self
    where
        F: FnMut(&str) -> Option<std::ffi::OsString>,
    {
        let home_dir = get_env("XFADE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or(platform_home)
            .unwrap_or_else(|| PathBuf::from("."));

        let config_dir = get_env("XFADE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".config"));

        let data_dir = get_env("XFADE_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.join("xfade"));

        Self {
            home_dir,
            config_dir,
            data_dir,
        }
    }

    pub fn model_map_templates_path(&self) -> PathBuf {
        self.config_dir
            .join("xfade")
            .join("model_map_templates.json")
    }

    pub fn presets_path(&self) -> PathBuf {
        self.config_dir.join("xfade").join("presets.json")
    }

    /// Legacy platform-specific config path (e.g. `~/Library/Application Support/xfade/model_map_templates.json` on macOS),
    /// returned only when it differs from [`Self::model_map_templates_path`].
    pub fn legacy_platform_templates_path(&self) -> Option<PathBuf> {
        let primary = self.model_map_templates_path();
        dirs::config_dir()
            .map(|d| d.join("xfade").join("model_map_templates.json"))
            .filter(|p| p != &primary)
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("xfade.db")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_base_isolates_all_paths_under_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_base(dir.path());
        assert!(paths.home_dir.starts_with(dir.path()));
        assert!(paths.config_dir.starts_with(dir.path()));
        assert!(paths.data_dir.starts_with(dir.path()));
        assert!(paths.model_map_templates_path().starts_with(dir.path()));
        assert!(paths.db_path().starts_with(dir.path()));
    }

    #[test]
    fn from_lookup_defaults_match_core_and_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_lookup(|_| None, Some(dir.path().to_path_buf()));
        assert_eq!(paths.config_dir, dir.path().join(".config"));
        assert_eq!(paths.data_dir, dir.path().join(".config").join("xfade"));
        assert_eq!(
            paths.presets_path(),
            dir.path()
                .join(".config")
                .join("xfade")
                .join("presets.json")
        );
        assert_eq!(
            paths.model_map_templates_path(),
            dir.path()
                .join(".config")
                .join("xfade")
                .join("model_map_templates.json")
        );
    }
}
