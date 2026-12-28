use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToolKind {
    #[serde(rename = "claude", alias = "claude-code")]
    ClaudeCode,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "opencode", alias = "open-code")]
    OpenCode,
    #[serde(rename = "pi")]
    Pi,
    #[serde(rename = "omp", alias = "oh-my-pi", alias = "ohmy")]
    OhMyPi,
    #[serde(rename = "aider")]
    Aider,
    #[serde(rename = "cline")]
    Cline,
    #[serde(rename = "hermes")]
    Hermes,
    #[serde(rename = "openclaw", alias = "open-claw")]
    OpenClaw,
    #[serde(rename = "agy", alias = "antigravity")]
    Agy,
}

impl ToolKind {
    pub const ALL: [ToolKind; 10] = [
        ToolKind::ClaudeCode,
        ToolKind::Codex,
        ToolKind::OpenCode,
        ToolKind::Pi,
        ToolKind::OhMyPi,
        ToolKind::Aider,
        ToolKind::Cline,
        ToolKind::Hermes,
        ToolKind::OpenClaw,
        ToolKind::Agy,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ToolKind::ClaudeCode => "claude",
            ToolKind::Codex => "codex",
            ToolKind::OpenCode => "opencode",
            ToolKind::Pi => "pi",
            ToolKind::OhMyPi => "omp",
            ToolKind::Aider => "aider",
            ToolKind::Cline => "cline",
            ToolKind::Hermes => "hermes",
            ToolKind::OpenClaw => "openclaw",
            ToolKind::Agy => "agy",
        }
    }

    /// Whether this tool's adapter registers `provider.extra.model_list` with
    /// its native model picker (Claude Code, Codex, Aider and Hermes are
    /// single-model and ignore the list).
    pub fn supports_model_list(&self) -> bool {
        matches!(
            self,
            ToolKind::OpenCode
                | ToolKind::Pi
                | ToolKind::OhMyPi
                | ToolKind::Cline
                | ToolKind::OpenClaw
                | ToolKind::Agy
        )
    }

    /// Human-readable label for UI surfaces (tray menu, pickers).
    pub fn label(&self) -> &'static str {
        match self {
            ToolKind::ClaudeCode => "Claude Code",
            ToolKind::Codex => "Codex",
            ToolKind::OpenCode => "OpenCode",
            ToolKind::Pi => "Pi",
            ToolKind::OhMyPi => "Oh My Pi",
            ToolKind::Aider => "Aider",
            ToolKind::Cline => "Cline",
            ToolKind::Hermes => "Hermes Agent",
            ToolKind::OpenClaw => "OpenClaw",
            ToolKind::Agy => "Antigravity",
        }
    }

    /// Normalize tool aliases (e.g. `claude-code` -> `claude`, `open-code` -> `opencode`,
    /// `antigravity` -> `agy`) while preserving unknown strings such as `"*"`.
    pub fn canonical_str(raw: &str) -> &str {
        let trimmed = raw.trim();
        match trimmed.parse::<Self>() {
            Ok(kind) => kind.as_str(),
            Err(_) => trimmed,
        }
    }
}

impl fmt::Display for ToolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ToolKind {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "claude" | "claude-code" => Ok(ToolKind::ClaudeCode),
            "codex" => Ok(ToolKind::Codex),
            "opencode" | "open-code" => Ok(ToolKind::OpenCode),
            "pi" => Ok(ToolKind::Pi),
            "omp" | "oh-my-pi" | "ohmy" => Ok(ToolKind::OhMyPi),
            "aider" => Ok(ToolKind::Aider),
            "cline" => Ok(ToolKind::Cline),
            "hermes" => Ok(ToolKind::Hermes),
            "openclaw" | "open-claw" => Ok(ToolKind::OpenClaw),
            "agy" | "antigravity" => Ok(ToolKind::Agy),
            _ => Err(format!(
                "unknown tool: {s} (expected claude|codex|opencode|pi|omp|aider|cline|hermes|openclaw|agy)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderProtocol {
    #[default]
    Chat,
    Messages,
    Responses,
    Gemini,
}

/// Mapping from provider ID (or "*") to upstream model name.
pub type ProviderModelMap = std::collections::BTreeMap<String, String>;

/// Global client model alias mapping dictionary: client_model -> (provider_id -> upstream_model).
pub type ModelMappings = std::collections::BTreeMap<String, ProviderModelMap>;

/// Snapshot of routing v2 tables bundled inside a [`ModelMapProfile`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelMapProfileBundle {
    #[serde(default)]
    pub tier_routes: Vec<crate::store::db::TierRouteRow>,
    #[serde(default)]
    pub model_overrides: Vec<crate::store::db::ModelOverrideRow>,
}

/// Named snapshot of [`ModelMappings`] (and optional routing v2 bundle) for quick profile switching.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelMapProfile {
    pub name: String,
    pub description: String,
    pub mappings: ModelMappings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<ModelMapProfileBundle>,
    pub is_active: bool,
    pub updated_at: String,
}

impl ProviderProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Messages => "messages",
            Self::Responses => "responses",
            Self::Gemini => "gemini",
        }
    }

    /// Default endpoint path suffix for this protocol.
    pub fn default_endpoint(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Messages => "messages",
            Self::Responses => "responses",
            Self::Gemini => "gemini",
        }
    }
}

impl std::fmt::Display for ProviderProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for ProviderProtocol {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "chat" | "openai" => Ok(Self::Chat),
            "messages" | "anthropic" => Ok(Self::Messages),
            "responses" | "codex" => Ok(Self::Responses),
            "gemini" | "google" => Ok(Self::Gemini),
            _ => Err(format!(
                "unknown protocol: '{s}' (expected chat|messages|responses|gemini)"
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Provider {
    pub id: String,
    pub tool: ToolKind,
    pub base_url: Option<String>,
    pub key_ref: String,
    #[serde(default)]
    pub protocol: ProviderProtocol,
    #[serde(default)]
    pub extra: serde_json::Value,
    #[serde(default)]
    pub is_active: bool,
}

impl Provider {
    pub fn new(id: impl Into<String>, tool: ToolKind, base_url: Option<String>) -> Self {
        let id = id.into();
        let protocol = if (tool == ToolKind::ClaudeCode && base_url.is_none())
            || base_url
                .as_deref()
                .is_some_and(|u| u.contains("anthropic.com"))
        {
            ProviderProtocol::Messages
        } else if tool == ToolKind::Agy
            || base_url
                .as_deref()
                .is_some_and(|u| u.contains("generativelanguage.googleapis.com"))
        {
            ProviderProtocol::Gemini
        } else {
            ProviderProtocol::Chat
        };
        Self {
            key_ref: format!("xfade/{}/{}", tool.as_str(), id),
            id,
            tool,
            base_url,
            protocol,
            extra: serde_json::Value::Null,
            is_active: false,
        }
    }

    pub fn with_protocol(mut self, protocol: ProviderProtocol) -> Self {
        self.protocol = protocol;
        self
    }

    /// `base_url == None` means official login (clears third-party config).
    pub fn is_official(&self) -> bool {
        self.base_url.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_kind_roundtrip() {
        for t in ToolKind::ALL {
            let s = t.as_str();
            assert_eq!(s.parse::<ToolKind>().unwrap(), t);
            let json = serde_json::to_string(&t).unwrap();
            assert_eq!(json, format!("\"{s}\""));
            let back: ToolKind = serde_json::from_str(&json).unwrap();
            assert_eq!(back, t);
        }
    }

    #[test]
    fn tool_kind_legacy_aliases_deserialize_and_canonicalize() {
        let cases = [
            ("claude-code", ToolKind::ClaudeCode, "claude"),
            ("open-code", ToolKind::OpenCode, "opencode"),
            ("oh-my-pi", ToolKind::OhMyPi, "omp"),
            ("ohmy", ToolKind::OhMyPi, "omp"),
            ("open-claw", ToolKind::OpenClaw, "openclaw"),
            ("antigravity", ToolKind::Agy, "agy"),
        ];
        for (alias, expected, canon) in cases {
            assert_eq!(alias.parse::<ToolKind>().unwrap(), expected);
            assert_eq!(ToolKind::canonical_str(alias), canon);
            let parsed: ToolKind = serde_json::from_str(&format!("\"{alias}\"")).unwrap();
            assert_eq!(parsed, expected);
        }
        assert_eq!(ToolKind::canonical_str("*"), "*");
        assert_eq!(ToolKind::canonical_str("  claude-code  "), "claude");
    }

    #[test]
    fn model_list_support_matches_native_adapter_coverage() {
        for tool in ToolKind::ALL {
            let expected = matches!(
                tool,
                ToolKind::OpenCode
                    | ToolKind::Pi
                    | ToolKind::OhMyPi
                    | ToolKind::Cline
                    | ToolKind::OpenClaw
                    | ToolKind::Agy
            );
            assert_eq!(tool.supports_model_list(), expected, "{tool}");
        }
    }

    #[test]
    fn provider_key_ref_scoped_by_tool_and_id() {
        let p = Provider::new("kimi", ToolKind::Codex, Some("https://x".into()));
        assert_eq!(p.key_ref, "xfade/codex/kimi");
        assert!(!p.is_active);
        assert!(p.extra.is_null());
    }

    #[test]
    fn provider_serde_roundtrip() {
        let p = Provider::new("a", ToolKind::ClaudeCode, None);
        let s = serde_json::to_string(&p).unwrap();
        let back: Provider = serde_json::from_str(&s).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn provider_protocol_serde_and_from_str() {
        assert_eq!(
            "chat".parse::<ProviderProtocol>().unwrap(),
            ProviderProtocol::Chat
        );
        assert_eq!(
            "messages".parse::<ProviderProtocol>().unwrap(),
            ProviderProtocol::Messages
        );
        assert_eq!(
            "anthropic".parse::<ProviderProtocol>().unwrap(),
            ProviderProtocol::Messages
        );
        assert_eq!(
            "responses".parse::<ProviderProtocol>().unwrap(),
            ProviderProtocol::Responses
        );
        assert_eq!(
            "codex".parse::<ProviderProtocol>().unwrap(),
            ProviderProtocol::Responses
        );
    }

    #[test]
    fn provider_protocol_inference_defaults() {
        let p_claude = Provider::new("official", ToolKind::ClaudeCode, None);
        assert_eq!(p_claude.protocol, ProviderProtocol::Messages);

        let p_anthropic = Provider::new(
            "anthropic-custom",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        );
        assert_eq!(p_anthropic.protocol, ProviderProtocol::Messages);

        let p_chat = Provider::new(
            "deepseek",
            ToolKind::ClaudeCode,
            Some("https://api.deepseek.com".into()),
        );
        assert_eq!(p_chat.protocol, ProviderProtocol::Chat);
    }
}
