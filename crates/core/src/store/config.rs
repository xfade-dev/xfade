use crate::error::{CoreError, Result};
use crate::models::ToolKind;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::str::FromStr;

/// Secret storage backend.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SecretsBackend {
    /// System keychain (macOS Keychain / Windows Credential Manager / Linux Secret Service).
    #[default]
    Keyring,
    /// Local JSON file (`secrets.json`, owner-only 0600). Avoids keychain auth prompts.
    File,
}

impl std::fmt::Display for SecretsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SecretsBackend::Keyring => "keyring",
            SecretsBackend::File => "file",
        })
    }
}

impl FromStr for SecretsBackend {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "keyring" => Ok(SecretsBackend::Keyring),
            "file" => Ok(SecretsBackend::File),
            _ => Err(format!(
                "unknown secrets backend: {s} (expected keyring|file)"
            )),
        }
    }
}

/// Key_ref used to store the global API key in the secret store (not in
/// `config.json`, so it stays under the secret backend's protection).
pub const GLOBAL_API_KEY_REF: &str = "xfade/global/api_key";

fn default_true() -> bool {
    true
}

/// Global config, persisted at `<data_dir>/config.json`.
///
/// `base_url` and `model` act as shared defaults for every tool (like CC Switch's
/// "general" config): a provider that doesn't specify its own value falls back to
/// these. The global API key lives in the secret store under [`GLOBAL_API_KEY_REF`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Secret storage backend for all tools.
    #[serde(default)]
    pub secrets: SecretsBackend,
    /// Global default base URL, applied when a provider omits `base_url`.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Global default model, applied when a provider omits `model`.
    #[serde(default)]
    pub model: Option<String>,
    /// Global default API type for Pi/OMP (`openai-completions` | `anthropic-messages`).
    /// Ignored by tools that don't support multiple wire protocols (claude/codex/opencode).
    #[serde(default)]
    pub api: Option<String>,
    /// On macOS, grant "allow all applications" ACL when creating/updating Keychain
    /// entries so Homebrew upgrades (which change ad-hoc binary cdhash) don't
    /// re-trigger authorization prompts. Defaults to `true`.
    #[serde(default = "default_true")]
    pub keychain_allow_all: bool,
    /// TTFT (Time To First Token) timeout in seconds for proxy requests.
    /// Defaults to `90` when unset (`None`).
    #[serde(default)]
    pub ttft_timeout_secs: Option<u64>,
    /// Chunk-to-chunk idle timeout in seconds during an active response stream.
    /// Defaults to `60` when unset (`None`).
    #[serde(default)]
    pub idle_timeout_secs: Option<u64>,
    /// Reject proxy requests that do not carry a valid per-tool client token
    /// (`xfade-local-<tool>-*`, issued by `xfade use`). Off by default so plain
    /// `curl` and unmanaged clients keep working on the loopback listener; turn
    /// it on to stop other local processes from spending upstream keys.
    /// Read when the proxy starts: restart the daemon after changing it.
    #[serde(default)]
    pub require_client_token: bool,
    /// Agent tools shown as tabs on the home screen. `None` means automatic
    /// mode (Claude Code, Codex, and every tool with at least one provider).
    /// `Some(list)` is an explicit user selection (including `Some([])`).
    /// Stored as raw ids so a typo in this display preference can never make
    /// `config.json` unloadable; unknown ids are ignored (see
    /// [`Config::visible_tool_kinds`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_tools: Option<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            secrets: SecretsBackend::default(),
            base_url: None,
            model: None,
            api: None,
            keychain_allow_all: true,
            ttft_timeout_secs: None,
            idle_timeout_secs: None,
            require_client_token: false,
            visible_tools: None,
        }
    }
}

impl Config {
    /// Explicitly configured visible tools as `ToolKind`s, or `None` when in
    /// automatic mode. Unknown ids are dropped, duplicates removed, and tools
    /// ordered like `ToolKind::ALL`.
    pub fn visible_tool_kinds(&self) -> Option<Vec<ToolKind>> {
        self.visible_tools.as_ref().map(|ids| {
            ToolKind::ALL
                .iter()
                .copied()
                .filter(|t| ids.iter().any(|id| id.trim().parse::<ToolKind>() == Ok(*t)))
                .collect()
        })
    }

    /// Store an explicit list of visible tools in canonical order.
    pub fn set_visible_tool_kinds(&mut self, tools: &[ToolKind]) {
        self.visible_tools = Some(
            ToolKind::ALL
                .iter()
                .filter(|t| tools.contains(t))
                .map(|t| t.as_str().to_string())
                .collect(),
        );
    }

    /// Clear the explicit list so home-screen tabs return to automatic mode.
    pub fn clear_visible_tools(&mut self) {
        self.visible_tools = None;
    }
}

impl Config {
    /// Load config from `<dir>/config.json`, returning `Ok(Config::default())`
    /// only when the file does not exist and propagating IO/JSON errors.
    pub fn try_load(dir: &Path) -> Result<Config> {
        let path = dir.join("config.json");
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| CoreError::ConfigParse {
                path: path.display().to_string(),
                msg: e.to_string(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(CoreError::Io(e)),
        }
    }

    /// Load config from `<dir>/config.json`; a missing or invalid file yields defaults.
    pub fn load(dir: &Path) -> Config {
        Self::try_load(dir).unwrap_or_default()
    }

    /// Persist config to `<dir>/config.json` atomically with private permissions.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let s = serde_json::to_string_pretty(self)?;
        crate::fsutil::write_private(&dir.join("config.json"), s.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_missing_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config::load(dir.path());
        assert_eq!(c.secrets, SecretsBackend::Keyring);
        assert!(c.keychain_allow_all);
        assert_eq!(c.ttft_timeout_secs, None);
        assert_eq!(c.idle_timeout_secs, None);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config {
            secrets: SecretsBackend::File,
            base_url: Some("https://x".into()),
            model: Some("glm-5".into()),
            api: Some("anthropic-messages".into()),
            keychain_allow_all: false,
            ttft_timeout_secs: Some(120),
            idle_timeout_secs: Some(90),
            require_client_token: true,
            ..Config::default()
        };
        c.save(dir.path()).unwrap();
        let loaded = Config::load(dir.path());
        assert_eq!(loaded.secrets, SecretsBackend::File);
        assert_eq!(loaded.base_url.as_deref(), Some("https://x"));
        assert_eq!(loaded.model.as_deref(), Some("glm-5"));
        assert_eq!(loaded.api.as_deref(), Some("anthropic-messages"));
        assert!(!loaded.keychain_allow_all);
        assert_eq!(loaded.ttft_timeout_secs, Some(120));
        assert_eq!(loaded.idle_timeout_secs, Some(90));
        assert!(loaded.require_client_token);
    }

    #[test]
    fn require_client_token_defaults_off_for_existing_configs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), r#"{"secrets":"file"}"#).unwrap();
        assert!(!Config::load(dir.path()).require_client_token);
    }

    #[test]
    fn try_load_errors_on_corrupt_json_instead_of_silently_defaulting() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{not-json").unwrap();
        assert!(Config::try_load(dir.path()).is_err());
    }

    #[test]
    fn backend_roundtrip_str() {
        assert_eq!(
            "file".parse::<SecretsBackend>().unwrap(),
            SecretsBackend::File
        );
        assert_eq!(
            "keyring".parse::<SecretsBackend>().unwrap(),
            SecretsBackend::Keyring
        );
        assert!(SecretsBackend::File.to_string() == "file");
        assert!("bogus".parse::<SecretsBackend>().is_err());
    }

    #[test]
    fn visible_tools_default_to_auto_mode_and_omit_field_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config::default();
        assert_eq!(c.visible_tool_kinds(), None);
        c.save(dir.path()).unwrap();
        let raw = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
        assert!(
            !raw.contains("visible_tools"),
            "auto mode must not write visible_tools:\n{raw}"
        );
    }

    #[test]
    fn visible_tools_ignore_unknown_ids_dedupe_and_keep_canonical_order() {
        let c = Config {
            visible_tools: Some(vec![
                "cline".into(),
                "not-a-tool".into(),
                "claude-code".into(),
                "cline".into(),
            ]),
            ..Config::default()
        };
        assert_eq!(
            c.visible_tool_kinds(),
            Some(vec![ToolKind::ClaudeCode, ToolKind::Cline])
        );
    }

    #[test]
    fn set_visible_tool_kinds_and_empty_selection_roundtrip_through_config_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.set_visible_tool_kinds(&[ToolKind::OpenCode, ToolKind::Agy, ToolKind::ClaudeCode]);
        c.save(dir.path()).unwrap();
        let loaded = Config::load(dir.path());
        assert_eq!(
            loaded.visible_tool_kinds(),
            Some(vec![
                ToolKind::ClaudeCode,
                ToolKind::OpenCode,
                ToolKind::Agy
            ])
        );

        // Explicit empty list differs from None (auto mode).
        c.set_visible_tool_kinds(&[]);
        c.save(dir.path()).unwrap();
        let loaded = Config::load(dir.path());
        assert_eq!(loaded.visible_tool_kinds(), Some(Vec::new()));

        // Clearing returns to auto mode and omits the field on save.
        c.clear_visible_tools();
        c.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).visible_tool_kinds(), None);
        let raw = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
        assert!(!raw.contains("visible_tools"), "{raw}");

        // A config written before this field existed stays in auto mode.
        std::fs::write(dir.path().join("config.json"), r#"{"secrets":"file"}"#).unwrap();
        assert_eq!(Config::load(dir.path()).visible_tool_kinds(), None);
    }
}
