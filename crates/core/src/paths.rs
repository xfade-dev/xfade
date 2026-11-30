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

    /// Resolve paths from environment variables with platform fallbacks.
    pub fn from_env() -> Self {
        let home_dir = std::env::var_os("XFADE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));

        let config_dir = std::env::var_os("XFADE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::config_dir)
            .unwrap_or_else(|| home_dir.join(".config"));

        let data_dir = std::env::var_os("XFADE_DATA_DIR")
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
}
