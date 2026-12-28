use clap::{Parser, Subcommand};
use clap_complete::Shell;
use std::path::PathBuf;
use xfade_core::{CoreError, ProviderProtocol, ToolKind};

pub(crate) const ROOT_HELP_TEMPLATE: &str = "\
{about-with-newline}
Usage:
  xfade <COMMAND> [OPTIONS]
  xfade <TOOL> [PROVIDER] [-- <ARGS>...]

CORE ROUTING & SWITCHING:
  use          Switch provider (default: local gateway; --direct: write to disk)
  run          Run a tool CLI with a provider injected via env vars (zero disk mutation)
  ls           List providers
  status       View current status (daemon, routes, circuit breaker, and trust status)
  current      Show the currently-active provider per tool
  tui          Interactive TUI for switching providers
  route        Tier Routing v2 matrix, explain, apply, suggest, and undo
  catalog      Provider model catalog management

GATEWAY & TRAFFIC GOVERNANCE:
  serve        Start the local proxy service / manage the daemon
  proxy        Proxy route management (primary/fallback provider order)
  model-map    Explicit model mappings across upstreams (alias: mm)
  pricing      Manage model pricing catalogs, custom overrides, and live sync
  stats        Request stats aggregation and cost estimation
  sessions     Unified session view: conversations seen by the local gateway

SECURITY & TRUST:
  doctor       Run security health check and credential hygiene audit (--fix)
  audit        View and export structured security audit logs
  egress       Manage outbound egress whitelist and SSRF guard policy
  handover     Generate seamless handover brief from recent session and git state

CONFIGURATION & ASSETS:
  add          Add a provider (omit NAME to enter interactive mode)
  edit         Edit a provider
  rm           Remove a provider (the active one cannot be removed)
  import       Manually import the tool's current config as the imported snapshot
  presets      List built-in presets
  config       View or set global config (e.g. secrets backend)
  backup       Backup management

TOOL LAUNCHERS (Zero-config instant run):
  claude       Launch Claude Code via in-process gateway (--direct: raw key)
  codex        Launch Codex via in-process gateway (--direct: raw key)
  opencode     Launch OpenCode via in-process gateway (--direct: raw key)
  aider        Launch Aider via in-process gateway (--direct: raw key)
  pi, omp      Launch Pi / Oh My Pi
  cline        Launch Cline
  hermes       Launch Hermes Agent
  openclaw     Launch OpenClaw
  agy          Launch Antigravity via in-process gateway (--direct: raw key)

GENERAL:
  self-update  Update xfade to the latest GitHub release
  completion   Generate shell completions
  project      Show the analyzer's fingerprint of the current project

{options}
Use 'xfade <command> --help' for more information about a specific command.
";

#[derive(Parser)]
#[command(
    name = "xfade",
    version,
    about = "Vendor-neutral, zero-raw-key gateway for AI coding CLIs",
    help_template = ROOT_HELP_TEMPLATE
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) cmd: Option<Cmd>,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Add a provider (omit NAME to enter interactive mode)
    Add {
        /// Provider name, e.g. `xfade add kimi --tool claude ...`
        name: Option<String>,
        #[arg(long)]
        tool: Option<ToolKind>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, conflicts_with_all = ["key_stdin", "key_env"])]
        key: Option<String>,
        /// Read the API key from stdin (avoids shell history and process list exposure)
        #[arg(long, conflicts_with_all = ["key", "key_env"])]
        key_stdin: bool,
        /// Read the API key from an environment variable
        #[arg(long, value_name = "VAR", conflicts_with_all = ["key", "key_stdin"])]
        key_env: Option<String>,
        /// Tool-specific config, repeatable: --set model=kimi-k2.5
        #[arg(long = "set", value_parser = parse_kv)]
        sets: Vec<(String, String)>,
        /// Force official login (ignore the global base_url)
        #[arg(long)]
        official: bool,
        /// Upstream protocol format (chat, messages, or responses)
        #[arg(long)]
        protocol: Option<ProviderProtocol>,
        /// Claude Code only: model for the `opus` slot (ANTHROPIC_DEFAULT_OPUS_MODEL)
        #[arg(long)]
        opus_model: Option<String>,
        /// Claude Code only: model for the `sonnet` slot (ANTHROPIC_DEFAULT_SONNET_MODEL)
        #[arg(long)]
        sonnet_model: Option<String>,
        /// Claude Code only: model for the `haiku` slot (ANTHROPIC_DEFAULT_HAIKU_MODEL)
        #[arg(long)]
        haiku_model: Option<String>,
    },
    /// List providers
    Ls {
        #[arg(long)]
        tool: Option<ToolKind>,
    },
    /// Switch provider
    Use {
        name: String,
        #[arg(long)]
        tool: Option<ToolKind>,
        /// Direct mode: write raw upstream API key into client config on disk instead of using the local gateway
        #[arg(long)]
        direct: bool,
    },
    /// Run a tool CLI with a provider injected via env vars (no config changes; shorthand: `xfade claude <name>`)
    Run {
        /// Provider name (as shown in `xfade ls`)
        name: String,
        #[arg(long)]
        tool: Option<ToolKind>,
        /// Bind this window to a saved model map profile via a scoped local gateway token (or set XFADE_PROFILE)
        #[arg(long)]
        profile: Option<String>,
        /// Arguments after `--` are passed to the tool itself
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Show the currently-active provider per tool
    Current,
    /// View current status (daemon, routes, circuit breaker, and trust status)
    Status,
    /// Run security health check and credential hygiene audit
    Doctor {
        /// Run deep security inspection across client configurations, permissions, and gateway bindings
        #[arg(long, default_value_t = true)]
        security: bool,
        /// Automatically remediate file permissions and convert exposed configs to loopback gateway
        #[arg(long)]
        fix: bool,
        /// Exit non-zero when trust is not GUARDED (for CI / automation gate)
        #[arg(long)]
        strict: bool,
    },
    /// View and export structured security audit logs
    Audit {
        /// Filter audit logs by client tool (e.g. claude, codex, opencode)
        #[arg(long)]
        tool: Option<ToolKind>,
        /// Number of recent records to display (default: 20)
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Export all audit logs instead of viewing recent table
        #[arg(long)]
        export: bool,
        /// Export format (json or csv, default: json)
        #[arg(long, default_value = "json")]
        format: String,
    },
    /// Manage outbound egress whitelist and SSRF guard policy
    Egress {
        #[command(subcommand)]
        cmd: Option<EgressCmd>,
    },
    /// Explicit model mappings across upstreams
    #[command(name = "model-map", alias = "mm")]
    ModelMap {
        #[command(subcommand)]
        cmd: ModelMapCmd,
    },
    /// Tier Routing v2 matrix, explain, apply, suggest, and undo
    Route {
        #[command(subcommand)]
        cmd: RouteCmd,
    },
    /// Provider model catalog management
    Catalog {
        #[command(subcommand)]
        cmd: CatalogCmd,
    },
    /// Edit a provider
    Edit {
        name: String,
        #[arg(long)]
        tool: Option<ToolKind>,
        #[arg(long)]
        base_url: Option<String>,
        /// Wire protocol the upstream speaks (`chat`, `messages`, or `responses`)
        #[arg(long)]
        protocol: Option<ProviderProtocol>,
        #[arg(long, conflicts_with_all = ["key_stdin", "key_env"])]
        key: Option<String>,
        /// Read the API key from stdin (avoids shell history and process list exposure)
        #[arg(long, conflicts_with_all = ["key", "key_env"])]
        key_stdin: bool,
        /// Read the API key from an environment variable
        #[arg(long, value_name = "VAR", conflicts_with_all = ["key", "key_stdin"])]
        key_env: Option<String>,
        #[arg(long = "set", value_parser = parse_kv)]
        sets: Vec<(String, String)>,
        /// Claude Code only: model for the `opus` slot (ANTHROPIC_DEFAULT_OPUS_MODEL)
        #[arg(long)]
        opus_model: Option<String>,
        /// Claude Code only: model for the `sonnet` slot (ANTHROPIC_DEFAULT_SONNET_MODEL)
        #[arg(long)]
        sonnet_model: Option<String>,
        /// Claude Code only: model for the `haiku` slot (ANTHROPIC_DEFAULT_HAIKU_MODEL)
        #[arg(long)]
        haiku_model: Option<String>,
    },
    /// Remove a provider (the active one cannot be removed)
    Rm {
        name: String,
        #[arg(long)]
        tool: Option<ToolKind>,
    },
    /// List built-in presets
    Presets,
    /// View or set global config (e.g. secrets backend)
    Config {
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },
    /// Import configs (tool snapshot by default, or `cc-switch` to migrate from CC Switch)
    Import {
        #[arg(long)]
        tool: Option<ToolKind>,
        #[command(subcommand)]
        source: Option<ImportCmd>,
    },
    /// Backup management
    Backup {
        #[command(subcommand)]
        cmd: BackupCmd,
    },
    /// Generate shell completions
    Completion { shell: Shell },
    /// Start the local proxy service (OpenAI/Anthropic-compatible endpoints) / manage the daemon
    Serve {
        #[arg(long, default_value = "24860")]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Require `Authorization: Bearer <token>` (or `x-api-key`). Visible in the
        /// process list; prefer --auth-token-file. Mandatory for non-loopback --host.
        #[arg(long)]
        auth_token: Option<String>,
        /// Read the auth token from a file (keeps it out of the process list)
        #[arg(long, conflicts_with = "auth_token")]
        auth_token_file: Option<PathBuf>,
        /// Override TTFT (Time To First Token) timeout in seconds (defaults to config.json or 90s)
        #[arg(long)]
        ttft_timeout: Option<u64>,
        #[command(subcommand)]
        cmd: Option<ServeCmd>,
    },
    /// Proxy route management (primary/fallback provider order)
    Proxy {
        #[command(subcommand)]
        cmd: ProxyCmd,
    },
    /// Request stats aggregation
    Stats {
        #[arg(long, default_value = "7d")]
        since: String,
        #[arg(long, value_parser = ["provider", "model", "session"])]
        by: Option<String>,
    },
    /// Unified session view: conversations seen by the local gateway
    Sessions {
        #[command(subcommand)]
        cmd: Option<SessionsCmd>,
    },
    /// Show the analyzer's fingerprint of the current project (language / git pulse)
    Project,
    /// Update xfade to the latest GitHub release
    SelfUpdate,
    /// Generate a seamless handover brief from the recent session and git state
    Handover {
        /// Copy handover brief to system clipboard
        #[arg(long)]
        copy: bool,
        /// Only output the raw markdown brief (no formatting/hints)
        #[arg(long)]
        raw: bool,
    },
    /// Interactive TUI for switching providers
    Tui {
        #[arg(long)]
        tool: Option<ToolKind>,
    },
    /// Manage model pricing catalogs, custom overrides, and live synchronization
    Pricing {
        #[command(subcommand)]
        cmd: Option<PricingCmd>,
    },
    /// Launch Claude Code via in-process gateway (instant `run`; `--direct` for raw key)
    Claude(RunOpts),
    /// Launch Codex via in-process gateway (instant `run`; `--direct` for raw key)
    Codex(RunOpts),
    /// Launch OpenCode via in-process gateway (instant `run`; `--direct` for raw key)
    #[command(name = "opencode")]
    OpenCode(RunOpts),
    /// Launch Pi — config-file tool, instant launch unsupported (see `xfade use`)
    Pi(RunOpts),
    /// Launch Oh My Pi — config-file tool, instant launch unsupported (see `xfade use`)
    #[command(name = "omp", alias = "oh-my-pi")]
    OhMyPi(RunOpts),
    /// Launch Aider via in-process gateway (instant `run`; `--direct` for raw key)
    Aider(RunOpts),
    /// Launch Cline — config-file tool, instant launch unsupported (see `xfade use`)
    Cline(RunOpts),
    /// Launch Hermes Agent — config-file tool, instant launch unsupported (see `xfade use`)
    Hermes(RunOpts),
    /// Launch OpenClaw — config-file tool, instant launch unsupported (see `xfade use`)
    #[command(name = "openclaw")]
    OpenClaw(RunOpts),
    /// Launch Antigravity via in-process gateway (instant `run`; `--direct` for raw key)
    #[command(name = "agy", alias = "antigravity")]
    Agy(RunOpts),
}

/// Instant-launch options for the per-tool subcommands:
/// `xfade <tool> [name] [--model m] [--base-url u] [--key k] [--direct] [-- <args>]`.
#[derive(clap::Args)]
pub(crate) struct RunOpts {
    /// Provider or preset name; omit to launch the tool's active provider
    pub(crate) name: Option<String>,
    /// One-off model override (resolved to a provider/preset when NAME is omitted)
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// One-off endpoint override (flips an official provider to third-party)
    #[arg(long)]
    pub(crate) base_url: Option<String>,
    /// API key (stored key first, then the global key)
    #[arg(long, conflicts_with_all = ["key_stdin", "key_env"])]
    pub(crate) key: Option<String>,
    /// Read the API key from stdin (avoids shell history and process list exposure)
    #[arg(long, conflicts_with_all = ["key", "key_env"])]
    pub(crate) key_stdin: bool,
    /// Read the API key from an environment variable
    #[arg(long, value_name = "VAR", conflicts_with_all = ["key", "key_stdin"])]
    pub(crate) key_env: Option<String>,
    /// Bypass the local gateway and inject the raw upstream key (legacy)
    #[arg(long)]
    pub(crate) direct: bool,
    /// Bind this window to a saved model map profile via a scoped local gateway token (or set XFADE_PROFILE)
    #[arg(long)]
    pub(crate) profile: Option<String>,
    /// Capture and copy handover context from the previous session into clipboard
    #[arg(long)]
    pub(crate) handover: bool,
    /// Arguments after `--` are passed to the tool itself
    #[arg(last = true)]
    pub(crate) args: Vec<String>,
}

#[derive(Subcommand)]
pub(crate) enum ConfigCmd {
    /// Set a config value, e.g. `xfade config set secrets file`
    Set { key: String, value: String },
}

#[derive(Subcommand)]
pub(crate) enum ProxyCmd {
    /// Set proxy routes (primary → fallback, in argument order)
    Use {
        names: Vec<String>,
        /// Override the upstream model field (global fallback; passthrough the client's model when omitted)
        #[arg(long)]
        model: Option<String>,
        /// Per-provider model override, repeatable: --route-model <id>=<model>.
        /// Overrides --model for that provider; essential when upstreams have
        /// disjoint model catalogs.
        #[arg(long = "route-model", value_parser = parse_kv)]
        route_models: Vec<(String, String)>,
        /// [Deprecated] Legacy fallback protocol for chat-protocol routes: chat or messages.
        /// Provider protocol should be configured per provider via `xfade edit --protocol`.
        #[arg(long, value_parser = ["chat", "messages"], default_value = "chat")]
        target: String,
    },
    /// View current routes
    Status,
    /// Clear routes
    Clear,
    /// Toggle the Smart Fader (intent-aware local/cloud tiered routing)
    Smart {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Toggle failover on qualifying 4xx responses (401/403 and narrow 400 model-rejection).
    /// Default off; 429/5xx/transport errors always fail over.
    #[command(name = "failover-4xx")]
    Failover4xx {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Aggregate /v1/models across all routes and pin posts by the client-selected model.
    /// Default off (first-success passthrough).
    #[command(name = "models-merge")]
    ModelsMerge {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Toggle transparent session-handover injection on the next proxy request (L3).
    /// Default off. When on, pending model-switch context is prepended to the
    /// last user message (never elevated into system/instructions).
    #[command(name = "handover-inject")]
    HandoverInject {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Toggle authoritative Tier Routing v2 execution (on|off|status).
    #[command(name = "routing-v2")]
    RoutingV2 {
        #[arg(value_parser = ["on", "off", "status"])]
        state: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ServeCmd {
    /// Install as a user daemon/service (launchd on macOS, systemd --user on Linux)
    Install {
        #[arg(long, default_value = "24860")]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long)]
        auth_token: Option<String>,
    },
    /// Uninstall the daemon
    Uninstall,
    /// Legacy alias of `uninstall` (removes daemon registration)
    Stop,
    /// Query daemon status
    Status,
    /// Restart the running daemon (macOS: launchctl kickstart; Linux: systemd --user restart)
    Restart,
}

#[derive(Subcommand)]
pub(crate) enum SessionsCmd {
    /// Show one session's details and its model-switch timeline
    Show { id: String },
}

#[derive(Subcommand)]
pub(crate) enum ImportCmd {
    /// Migrate providers and keys from a CC Switch SQLite database into xfade
    #[command(name = "cc-switch")]
    CcSwitch {
        /// Explicit path to cc-switch.db or its containing directory
        #[arg(long)]
        path: Option<PathBuf>,
        /// Preview discovered providers without writing to xfade
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum BackupCmd {
    Ls {
        #[arg(long)]
        tool: ToolKind,
    },
    Restore {
        #[arg(long)]
        tool: ToolKind,
        file: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum EgressCmd {
    /// List current egress policy and permitted outbound domains
    List,
    /// Add a domain or host to the egress whitelist
    Add {
        /// Outbound domain to allow (e.g. api.example.com)
        domain: String,
    },
    /// Remove a domain from the egress whitelist
    Remove {
        /// Outbound domain to remove
        domain: String,
    },
    /// Set egress policy mode (registered or unrestricted)
    Policy {
        /// Mode: 'registered' (only registered provider endpoints and whitelist) or 'unrestricted'
        mode: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ModelMapCmd {
    /// Set mappings for a client model alias: xfade model-map set <alias> <provider>=<upstream_model>...
    Set {
        alias: String,
        /// Repeatable provider=model mappings (e.g. anthropic=claude-3-7-sonnet deepseek=deepseek-chat *=claude-3-7-sonnet)
        #[arg(required = true, value_parser = parse_kv)]
        mappings: Vec<(String, String)>,
        /// Allow mapping provider names not currently registered in xfade
        #[arg(long)]
        force: bool,
    },
    /// List all configured client model aliases and their upstream mappings
    #[command(alias = "list")]
    Ls,
    /// Remove a model mapping (omit provider to remove all mappings for the alias)
    Rm {
        alias: String,
        provider: Option<String>,
    },
    /// Clear all model mappings across all aliases
    Clear,
    /// Manage built-in and custom model map templates
    Template {
        #[command(subcommand)]
        cmd: ModelMapTemplateCmd,
    },
    /// Manage saved model map profiles for quick switching
    Profile {
        #[command(subcommand)]
        cmd: ModelMapProfileCmd,
    },
    /// Synchronize model map templates from OpenRouter catalog or a remote templates JSON
    Sync {
        /// Custom OpenRouter-compatible models URL or remote model_map_templates.json URL
        #[arg(long)]
        url: Option<String>,
        /// Preview synced template updates without writing ~/.config/xfade/model_map_templates.json
        #[arg(long)]
        dry_run: bool,
        /// Remove synced custom templates file and restore built-in defaults
        #[arg(long, conflicts_with = "url")]
        reset: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum RouteCmd {
    /// List the Tier Routing v2 matrix for a tool
    List {
        #[arg(long, default_value = "claude")]
        tool: String,
        #[arg(long)]
        json: bool,
        /// Skip probing running daemon for live circuit state
        #[arg(long)]
        offline: bool,
    },
    /// Explain how a client model name resolves through overrides and tier matrix
    Explain {
        tool: String,
        model: String,
        #[arg(long)]
        json: bool,
        /// Skip probing running daemon for live circuit state
        #[arg(long)]
        offline: bool,
    },
    /// Apply a preset RoutePlan to a tool's tier matrix
    Apply {
        preset: String,
        #[arg(long, default_value = "claude")]
        tool: String,
        #[arg(long, default_value = "*")]
        provider: String,
        #[arg(long)]
        force: bool,
        #[arg(long, conflicts_with = "replace_all")]
        replace: bool,
        #[arg(long)]
        replace_all: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Suggest a RoutePlan using L1 local rules
    Suggest {
        #[arg(long, default_value = "claude")]
        tool: String,
        #[arg(long, default_value = "cost-first")]
        strategy: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Undo the last RoutePlan commit for a tool
    Undo {
        #[arg(long, default_value = "claude")]
        tool: String,
        #[arg(long)]
        snapshot: Option<String>,
    },
    /// Remove a single cell from a tool's tier matrix
    Remove {
        #[arg(long, default_value = "claude")]
        tool: String,
        #[arg(long)]
        tier: String,
        #[arg(long)]
        provider: String,
        #[arg(long)]
        yes: bool,
    },
    /// Compare Legacy vs Tier Routing v2 execution plans across recent request logs
    ExecDiff {
        #[arg(long)]
        tool: Option<String>,
        #[arg(long, default_value_t = 14)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum CatalogCmd {
    /// Refresh persisted provider_catalog via /v1/models probing
    Refresh {
        #[arg(long)]
        provider: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ModelMapTemplateCmd {
    /// List all built-in and custom model map templates
    #[command(alias = "list")]
    Ls,
    /// Preview or apply a model map template to a provider (or '*')
    Apply {
        template_id: String,
        /// Target provider ID or '*'
        #[arg(long, default_value = "*")]
        provider: String,
        /// Probe the provider's /v1/models endpoint for automatic matching
        #[arg(long)]
        probe: bool,
        /// Replace all existing model mappings (default when --merge is not set)
        #[arg(long, conflicts_with = "merge")]
        replace: bool,
        /// Merge generated rules into existing model mappings
        #[arg(long, conflicts_with = "replace")]
        merge: bool,
        /// Preview matched rules without writing to the database
        #[arg(long)]
        dry_run: bool,
        /// Also save the resulting mappings as a named profile
        #[arg(long)]
        save_profile: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ModelMapProfileCmd {
    /// List all saved model map profiles
    #[command(alias = "list")]
    Ls,
    /// Snapshot current model mappings into a named profile
    Save {
        name: String,
        #[arg(long, default_value = "")]
        desc: String,
    },
    /// Switch to a saved profile (replaces active mappings by default)
    Use {
        name: String,
        /// Merge profile rules into existing mappings instead of replacing
        #[arg(long)]
        merge: bool,
    },
    /// Delete a saved profile
    Rm { name: String },
}

#[derive(Subcommand, Debug, Clone)]
pub enum PricingCmd {
    /// List active model pricing across custom, synced, and built-in layers
    List {
        /// Optional keyword or model filter
        #[arg(long, short)]
        filter: Option<String>,
    },
    /// Synchronize model pricing catalog from OpenRouter or custom URL
    Sync {
        /// Custom JSON endpoint URL (defaults to OpenRouter public models API)
        #[arg(long)]
        url: Option<String>,
    },
    /// Set a custom model pricing override (rates in USD per 1M tokens)
    Set {
        /// Target model pattern or name
        model: String,
        /// Input prompt token price in USD per 1M tokens (e.g. 2.00)
        #[arg(long, allow_hyphen_values = true)]
        input: f64,
        /// Output completion token price in USD per 1M tokens (e.g. 10.00)
        #[arg(long, allow_hyphen_values = true)]
        output: f64,
        /// Cached input read token price in USD per 1M tokens (defaults to 10% of input)
        #[arg(long, allow_hyphen_values = true)]
        cache_read: Option<f64>,
        /// Cache creation/write token price in USD per 1M tokens (defaults to 125% of input)
        #[arg(long, allow_hyphen_values = true)]
        cache_write: Option<f64>,
    },
    /// Remove a custom model pricing override
    Rm {
        /// Model pattern to remove
        model: String,
    },
    /// Reset pricing table (e.g. clear synced cache)
    Reset {
        /// Clear synced pricing entries
        #[arg(long)]
        synced: bool,
    },
}

pub(crate) fn parse_kv(s: &str) -> Result<(String, String), String> {
    s.split_once('=')
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .ok_or_else(|| format!("expected key=value, got {s}"))
}

/// Validate and collect repeatable `--route-model <id>=<model>` values.
/// An id must be one of the configured route names; ids cannot repeat and
/// neither side may be empty.
pub(crate) fn build_route_models(
    names: &[String],
    raw: &[(String, String)],
) -> Result<std::collections::BTreeMap<String, String>, CoreError> {
    let known: std::collections::HashSet<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut out = std::collections::BTreeMap::new();
    for (id, model) in raw {
        if id.is_empty() || model.is_empty() {
            return Err(CoreError::ConfigParse {
                path: "route-model".into(),
                msg: format!("expected <id>=<model> with non-empty parts, got {id:?}={model:?}"),
            });
        }
        if !known.contains(id.as_str()) {
            return Err(CoreError::ConfigParse {
                path: "route-model".into(),
                msg: format!("unknown provider id '{id}' (must be one of the route names)"),
            });
        }
        if out.contains_key(id) {
            return Err(CoreError::ConfigParse {
                path: "route-model".into(),
                msg: format!("duplicate --route-model for provider '{id}'"),
            });
        }
        out.insert(id.clone(), model.clone());
    }
    Ok(out)
}

/// --set value: use JSON when it parses (objects/arrays/numbers/booleans), otherwise treat as a string
pub(crate) fn parse_set_value(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|_| serde_json::Value::String(s.to_string()))
}

/// Claude Code per-slot model flags (opus/sonnet/haiku). Grouped so the
/// add/edit commands don't grow a long, slot-flavored parameter list.
#[derive(Default)]
pub(crate) struct PerSlotModels {
    pub(crate) opus: Option<String>,
    pub(crate) sonnet: Option<String>,
    pub(crate) haiku: Option<String>,
}

impl PerSlotModels {
    /// Convert to `extra` entries. These flags only make sense for Claude Code;
    /// using one on another tool is a usage error rather than something to
    /// silently ignore.
    pub(crate) fn entries(
        &self,
        tool: ToolKind,
    ) -> Result<Vec<(String, serde_json::Value)>, CoreError> {
        let mut out = Vec::new();
        for (flag, val) in [
            ("opus-model", &self.opus),
            ("sonnet-model", &self.sonnet),
            ("haiku-model", &self.haiku),
        ] {
            if let Some(v) = val {
                if tool != ToolKind::ClaudeCode {
                    return Err(CoreError::ConfigParse {
                        path: "args".into(),
                        msg: format!("`--{flag}` is only valid for `--tool claude`"),
                    });
                }
                out.push((flag.replace('-', "_"), serde_json::Value::String(v.clone())));
            }
        }
        Ok(out)
    }
}
