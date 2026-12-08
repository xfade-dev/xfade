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

    /// Resolve paths from environment variables, returning an error when neither
    /// `XFADE_HOME`, `HOME`, nor the platform home directory (`USERPROFILE` on
    /// Windows) can be determined.
    pub fn try_from_env() -> crate::error::Result<Self> {
        Self::try_from_lookup(|k| std::env::var_os(k), dirs::home_dir())
    }

    pub(crate) fn try_from_lookup<F>(
        mut get_env: F,
        platform_home: Option<PathBuf>,
    ) -> crate::error::Result<Self>
    where
        F: FnMut(&str) -> Option<std::ffi::OsString>,
    {
        let home_dir = get_env("XFADE_HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| get_env("HOME").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .or(platform_home)
            .ok_or_else(|| crate::error::CoreError::Keyring("HOME not set".into()))?;

        let config_dir = get_env("XFADE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".config"));

        let data_dir = get_env("XFADE_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.join("xfade"));

        Ok(Self {
            home_dir,
            config_dir,
            data_dir,
        })
    }

    pub(crate) fn from_lookup<F>(mut get_env: F, platform_home: Option<PathBuf>) -> Self
    where
        F: FnMut(&str) -> Option<std::ffi::OsString>,
    {
        let fallback_home = platform_home.or_else(|| Some(PathBuf::from(".")));
        Self::try_from_lookup(&mut get_env, fallback_home).unwrap_or_else(|_| Self {
            home_dir: PathBuf::from("."),
            config_dir: PathBuf::from(".config"),
            data_dir: PathBuf::from(".config").join("xfade"),
        })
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

    #[test]
    fn try_from_lookup_supports_windows_platform_home_and_home_override() {
        let win_profile = tempfile::tempdir().unwrap();
        let override_home = tempfile::tempdir().unwrap();

        // Native Windows shell: HOME unset, platform_home comes from USERPROFILE.
        let p1 =
            AppPaths::try_from_lookup(|_| None, Some(win_profile.path().to_path_buf())).unwrap();
        assert_eq!(p1.home_dir, win_profile.path());

        // Test / MSYS2 override: HOME set, overrides platform_home.
        let p2 = AppPaths::try_from_lookup(
            |k| (k == "HOME").then(|| override_home.path().as_os_str().to_os_string()),
            Some(win_profile.path().to_path_buf()),
        )
        .unwrap();
        assert_eq!(p2.home_dir, override_home.path());

        // Neither HOME nor platform_home: returns Err.
        assert!(AppPaths::try_from_lookup(|_| None, None).is_err());
    }
}
