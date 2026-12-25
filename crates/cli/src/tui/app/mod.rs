//! Testable state machine behind the TUI. Rendering lives in `ui.rs`;
//! everything here is pure logic over `Core` so it can be unit-tested
//! without a terminal.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use xfade_core::{AddProviderInput, Core, Provider, ProviderProtocol, SecretsBackend, ToolKind};

/// Normalized knob positions (0.0 = far local end, 1.0 = far cloud end).
pub const FADER_LOCAL: f32 = 0.2;
pub const FADER_CLOUD: f32 = 0.8;
/// Braille spinner frames shown while a latency probe is in flight.
pub const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// How long the fader/status highlight lasts after a successful switch.
const FLASH_DURATION: Duration = Duration::from_millis(450);
/// How long the open animation runs: the header gradients fade in while the
/// knob eases from center to the active provider's side. Long enough to be
/// clearly visible on launch — the terminal's alt-screen switch would otherwise
/// mask a shorter intro.
const INTRO_DURATION: Duration = Duration::from_millis(1200);

/// Fixed-choice fields are picked with Left/Right/Space instead of typed, so a
/// first-time user sees every valid value. Each entry is `(stored, shown)`.
pub const SECRETS_CHOICES: [(&str, &str); 2] = [("keyring", "keyring"), ("file", "file")];
pub const API_CHOICES: [(&str, &str); 2] = [
    ("openai-completions", "openai-completions"),
    ("anthropic-messages", "anthropic-messages"),
];
/// Pre-selected API type; matches what Pi/OMP/OpenClaw fall back to when unset.
const DEFAULT_API: &str = "openai-completions";
pub const PROTOCOL_CHOICES: [(&str, &str); 5] = [
    ("", "auto"),
    ("chat", "chat"),
    ("messages", "messages"),
    ("responses", "responses"),
    ("gemini", "gemini"),
];

/// Next/previous stored value in `choices`, wrapping. A current value outside
/// the list (e.g. hand-edited `config.json`) steps onto the first/last entry.
fn cycle_choice(choices: &[(&str, &str)], current: &str, forward: bool) -> String {
    let n = choices.len();
    let next = match choices.iter().position(|(v, _)| *v == current) {
        Some(i) if forward => (i + 1) % n,
        Some(i) => (i + n - 1) % n,
        None if forward => 0,
        None => n - 1,
    };
    choices[next].0.to_string()
}

/// Outcome of a latency probe against one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeResult {
    Ms(u128),
    Failed,
}

/// Every model a provider registers with its tool, minus the default
/// (`extra.model`). Mirrors `xfade_core::adapters::model_ids`, so the edit
/// form's Models row and the multi-select overlay show the same set the
/// adapters write — including ids that only exist in a tool-native
/// `extra.models` shape (Pi/OMP/OpenCode imports).
pub fn extra_model_list(extra: &serde_json::Value) -> Vec<String> {
    let default = extra.get("model").and_then(|v| v.as_str()).map(str::trim);
    xfade_core::adapters::model_ids(extra)
        .into_iter()
        .filter(|id| default != Some(id.as_str()))
        .collect()
}

/// Outcome of a `/v1/models` catalog probe against one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelProbeResult {
    Models(Vec<String>),
    Failed(String),
}

/// Cycle through discovered model candidates when the user presses Left/Right on
/// a model field. Returns `None` when no candidates are available.
pub fn cycle_model_candidate(
    candidates: &[String],
    current: &str,
    forward: bool,
) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let n = candidates.len();
    let next = match candidates.iter().position(|m| m == current) {
        Some(i) if forward => (i + 1) % n,
        Some(i) => (i + n - 1) % n,
        None if forward => 0,
        None => n - 1,
    };
    Some(candidates[next].clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditField {
    BaseUrl,
    Model,
    Protocol,
    ApiKey,
}

#[derive(Debug, Clone)]
pub struct EditState {
    pub provider_id: String,
    pub field: EditField,
    pub base_url: String,
    pub model: String,
    /// Extra models registered with the tool (`extra.model_list`); `model`
    /// stays the default.
    pub model_list: Vec<String>,
    pub protocol: String,
    pub api_key: String,
    pub available_models: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddField {
    Id,
    BaseUrl,
    Model,
    ApiKey,
    Protocol,
    Official,
}

#[derive(Debug, Clone)]
pub struct AddState {
    pub field: AddField,
    pub id: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub protocol: String,
    pub official: bool,
    /// Global defaults shown as placeholders. They are applied by `Core` when a
    /// field is left blank, not prefilled, so a blank field never looks like
    /// an editable value that silently comes back.
    pub global_base_url: Option<String>,
    pub global_model: Option<String>,
    /// Extra models registered with the tool (`extra.model_list`); `model`
    /// stays the default.
    pub model_list: Vec<String>,
    pub available_models: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigField {
    Secrets,
    BaseUrl,
    Model,
    Api,
    TtftTimeout,
    IdleTimeout,
    RequireClientToken,
    ApiKey,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeRoundStats {
    pub ok: u32,
    pub fail: u32,
    pub worst_ms: u128,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelProbeRoundStats {
    pub ok: u32,
    pub fail: u32,
    pub total: usize,
    pub keyring_err: bool,
}

#[derive(Debug, Clone)]
pub struct ConfigState {
    pub field: ConfigField,
    /// Backend this process is really using (not merely what `config.json`
    /// says), so a pending backend switch can't send a key to the old store.
    pub active_secrets: SecretsBackend,
    pub secrets: String,
    pub base_url: String,
    pub model: String,
    pub api: String,
    pub ttft_timeout_secs: String,
    pub idle_timeout_secs: String,
    pub require_client_token: bool,
    pub api_key: String,
    pub api_key_is_set: bool,
    pub api_key_checking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelMapField {
    Alias,
    Provider,
    UpstreamModel,
}

#[derive(Debug, Clone)]
pub struct ModelMapEdit {
    pub field: ModelMapField,
    pub alias: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub available_models: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateFocus {
    List,
    Rows,
}

#[derive(Debug, Clone)]
pub struct TemplatePickerState {
    pub templates: Vec<xfade_core::model_map_templates::ModelMapTemplate>,
    pub template_idx: usize,
    pub provider_idx: usize,
    pub merge: bool,
    pub preview: Vec<xfade_core::model_map_templates::ResolvedTemplateRule>,
    pub focus: TemplateFocus,
    pub selected_row: Option<usize>,
    pub has_manual_edits: bool,
    pub force_manual: bool,
    pub plan_preview: Option<xfade_core::router::plan::PlanPreview>,
}

#[derive(Debug, Clone)]
pub struct ProfilePickerState {
    pub profiles: Vec<xfade_core::models::ModelMapProfile>,
    pub selected: usize,
    pub merge: bool,
    pub saving_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExplainBarState {
    pub query: String,
    pub focused: bool,
    pub result: Option<xfade_core::router::execution::ExplainResult>,
}

#[derive(Debug, Clone)]
pub struct ExplainOverlayState {
    pub query: String,
    pub result: Option<xfade_core::router::execution::ExplainResult>,
}

#[derive(Debug, Clone)]
pub struct SuggestOverlayState {
    pub strategy_idx: usize,
    pub strategies: Vec<xfade_core::router::plan::SuggestStrategy>,
    pub plan: Option<xfade_core::router::plan::RoutePlan>,
    pub preview: Option<xfade_core::router::plan::PlanPreview>,
}

#[derive(Debug, Clone)]
pub struct UnmatchedFixItem {
    pub client_model: String,
    pub count: u64,
    pub inferred_tier: Option<xfade_core::model_alias::Tier>,
    pub provider_id: String,
    pub upstream_model: String,
    pub candidate_models: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UnmatchedFixOverlayState {
    pub items: Vec<UnmatchedFixItem>,
    pub selected: usize,
    pub as_override: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelMapTab {
    Rules,
    Templates,
    Profiles,
}

impl ModelMapTab {
    pub const ALL: [ModelMapTab; 3] = [Self::Rules, Self::Templates, Self::Profiles];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rules => "Rules",
            Self::Templates => "Templates",
            Self::Profiles => "Profiles",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelMapAction {
    FixUnmatched,
    Explain,
    Suggest,
    RefreshCatalog,
    SyncTemplates,
    ToggleMerge,
    Undo,
}

#[derive(Debug, Clone)]
pub struct ActionsMenuState {
    pub selected: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelMapKeyEffect {
    None,
    ProbeAll,
    ProbeTemplate,
    RefreshCatalog,
    SyncTemplates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesCursor {
    Matrix {
        tier_idx: usize,
        provider_idx: usize,
    },
    Override(usize),
}

#[derive(Debug, Clone)]
pub struct ModelMapState {
    pub tab: ModelMapTab,
    pub actions_menu: Option<ActionsMenuState>,
    pub rules_cursor: RulesCursor,
    pub matrix_col_offset: usize,
    pub matrix_providers: Vec<String>,
    pub models_merge: bool,
    pub selected_row: usize,
    pub rows: Vec<(String, String, String)>,
    pub editing: Option<ModelMapEdit>,
    pub provider_choices: Vec<String>,
    pub history_models: HashMap<String, Vec<String>>,
    pub catalog_fetched_at: HashMap<String, i64>,
    pub template_picker: Option<TemplatePickerState>,
    pub profile_picker: Option<ProfilePickerState>,
    pub matrix: Option<xfade_core::router::plan::RoutingMatrixView>,
    pub explain_bar: ExplainBarState,
    pub suggest_overlay: Option<SuggestOverlayState>,
    pub unmatched_overlay: Option<UnmatchedFixOverlayState>,
}

#[derive(Debug, Clone)]
pub struct RouteEntry {
    pub provider_id: String,
    pub enabled: bool,
    pub model: String,
    pub available_models: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RoutesState {
    pub entries: Vec<RouteEntry>,
    pub selected_row: usize,
    pub editing_model: bool,
    pub target_protocol: String,
    pub model_override: Option<String>,
    pub explain_bar: ExplainBarState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveScreen {
    Main,
    Edit,
    Add,
    Config,
    ModelMap,
    TemplatePicker,
    ProfilePicker,
    Explain,
    Suggest,
    UnmatchedFix,
    ActionsMenu,
    Routes,
    Backups,
    ConfirmDelete,
    ConfirmDirect,
    Help,
}

#[derive(Debug, Clone)]
pub struct BackupPickerState {
    pub items: Vec<std::path::PathBuf>,
    pub selected: usize,
    pub confirm_restore: bool,
}

pub struct App {
    pub tool: ToolKind,
    pub providers: Vec<Provider>,
    pub selected: usize,
    pub message: Option<String>,
    pub edit: Option<EditState>,
    pub add: Option<AddState>,
    pub config_edit: Option<ConfigState>,
    pub model_map: Option<ModelMapState>,
    pub routes_edit: Option<RoutesState>,
    /// Model picker overlay opened from a model field (Ctrl+P).
    pub model_picker: Option<ModelPickerState>,
    /// Multi-select model list overlay opened from the add/edit form (Ctrl+L).
    pub model_list: Option<ModelListState>,
    /// Overlay behind the `+` tab: tick which agent tools appear as tabs.
    pub tool_picker: Option<ToolPickerState>,
    /// Tabs shown in the tab bar: the configured visible tools plus the
    /// current one, in `ToolKind::ALL` order. Refreshed by `reload`.
    pub visible_tools: Vec<ToolKind>,
    pub delete_confirm: Option<String>,
    pub direct_confirm: Option<String>,
    pub backups_picker: Option<BackupPickerState>,
    /// Whether the `?` keyboard shortcuts overlay is open.
    pub show_help: bool,
    /// Shared full-detail Explain overlay (opened from Model Map or Routes).
    pub explain_overlay: Option<ExplainOverlayState>,
    /// Last model query entered in the Explain bar/overlay during this session.
    pub last_explain_query: Option<String>,
    /// Last observed terminal height (used to collapse the inline Explain bar below 22 rows).
    pub last_term_height: u16,
    /// Vertical scroll offset for the help overlay.
    pub help_scroll: u16,
    /// Character index cursor inside the currently focused text field.
    pub text_cursor: usize,
    /// provider id -> outcome of the latest `t` probe.
    pub probes: HashMap<String, ProbeResult>,
    /// Animated knob position; eased toward [`fader_target`] on every tick.
    pub fader_pos: f32,
    /// provider ids with in-flight probes (the `t` key probes all probeable
    /// providers of the current tool in parallel).
    pub probing: HashSet<String>,
    /// provider id -> outcome of the latest `p` (`/v1/models`) probe.
    pub model_probes: HashMap<String, ModelProbeResult>,
    /// provider ids with in-flight `/v1/models` probes.
    pub model_probing: HashSet<String>,
    /// Accumulators for the active latency probe round.
    pub probe_round: ProbeRoundStats,
    /// Accumulators for the active `/v1/models` probe round.
    pub model_probe_round: ModelProbeRoundStats,
    /// Background template sync in flight.
    pub template_syncing: bool,
    /// Background provider catalog refresh in flight.
    pub catalog_refreshing: bool,
    /// Frame counter driving the braille spinner.
    pub spinner_tick: usize,
    /// Trust status of the environment
    pub trust: xfade_core::security::TrustState,
    /// Active secrets backend used to label credentials accurately.
    pub secrets_backend: SecretsBackend,
    /// Tripped provider circuit snapshot from the daemon (`None` = not loaded).
    pub runtime_snapshot: Option<xfade_core::service::RuntimeSnapshot>,
    /// Timestamp of last trust state refresh (throttles expensive security scans)
    pub last_trust_refresh: Instant,
    /// Switch-flash highlight deadline; cleared by [`tick`] once expired.
    pub flash_until: Option<Instant>,
    /// Open-animation deadline; the header fades in and the knob slides until
    /// then. Cleared by [`tick`] once finished.
    pub intro_until: Option<Instant>,
    /// Set on the first key press; once true the knob always uses the snappy
    /// switch easing, so provider switches made during the intro window don't
    /// inherit the slow opening glide.
    pub user_interacted: bool,
}

impl App {
    pub fn new(tool: ToolKind, core: &Core) -> Self {
        let mut app = Self {
            tool,
            providers: Vec::new(),
            selected: 0,
            message: None,
            edit: None,
            add: None,
            config_edit: None,
            model_map: None,
            routes_edit: None,
            model_picker: None,
            model_list: None,
            tool_picker: None,
            visible_tools: Vec::new(),
            delete_confirm: None,
            direct_confirm: None,
            backups_picker: None,
            show_help: false,
            explain_overlay: None,
            last_explain_query: None,
            last_term_height: 24,
            help_scroll: 0,
            text_cursor: 0,
            probes: HashMap::new(),
            fader_pos: 0.5,
            probing: HashSet::new(),
            model_probes: HashMap::new(),
            model_probing: HashSet::new(),
            probe_round: ProbeRoundStats::default(),
            model_probe_round: ModelProbeRoundStats::default(),
            template_syncing: false,
            catalog_refreshing: false,
            spinner_tick: 0,
            trust: core
                .trust_state()
                .unwrap_or(xfade_core::security::TrustState::Guarded),
            secrets_backend: core
                .active_secrets_backend()
                .unwrap_or_else(|| core.config().secrets),
            runtime_snapshot: None,
            last_trust_refresh: Instant::now(),
            flash_until: None,
            intro_until: None,
            user_interacted: false,
        };
        app.reload(core);
        // Start centered and fade the header in, so the knob eases to the
        // active provider's side on open — a brief "xfade resolves the route"
        // intro instead of snapping straight to the target.
        app.intro_until = Some(Instant::now() + INTRO_DURATION);
        app
    }

    /// Refresh the provider list for the current tool; selection follows the
    /// active provider on first load and is clamped afterwards.
    pub fn reload(&mut self, core: &Core) {
        let previous = self.selected_provider().map(|p| p.id.clone());
        self.providers = core.list(Some(self.tool)).unwrap_or_default();
        self.secrets_backend = core
            .active_secrets_backend()
            .unwrap_or_else(|| core.config().secrets);
        if self.last_trust_refresh.elapsed() >= std::time::Duration::from_secs(3) {
            self.trust = core
                .trust_state()
                .unwrap_or(xfade_core::security::TrustState::Guarded);
            self.last_trust_refresh = Instant::now();
        }
        self.selected = self
            .providers
            .iter()
            .position(|p| Some(&p.id) == previous.as_ref())
            .or_else(|| self.providers.iter().position(|p| p.is_active))
            .unwrap_or(0);
        if self.selected >= self.providers.len() {
            self.selected = self.providers.len().saturating_sub(1);
        }
        self.refresh_visible_tools(core);
    }

    /// Tabs = the tools resolved by core (auto or explicit `visible_tools`),
    /// plus the current tool so it can never be switched away from by accident.
    fn refresh_visible_tools(&mut self, core: &Core) {
        let mut tools = core
            .visible_tools()
            .unwrap_or_else(|_| vec![ToolKind::ClaudeCode, ToolKind::Codex]);
        if !tools.contains(&self.tool) {
            tools.push(self.tool);
            tools.sort_by_key(|t| ToolKind::ALL.iter().position(|a| a == t));
        }
        self.visible_tools = tools;
    }

    pub fn next(&mut self) {
        if !self.providers.is_empty() {
            self.selected = (self.selected + 1) % self.providers.len();
        }
    }

    pub fn prev(&mut self) {
        if !self.providers.is_empty() {
            self.selected = (self.selected + self.providers.len() - 1) % self.providers.len();
        }
    }

    pub fn first(&mut self) {
        self.selected = 0;
    }

    pub fn last(&mut self) {
        if !self.providers.is_empty() {
            self.selected = self.providers.len() - 1;
        }
    }

    fn switch_tool_to(&mut self, core: &Core, target: ToolKind) {
        if self.tool == target {
            return;
        }
        self.tool = target;
        // Drop state tied to the previous tool so `reload` doesn't try to carry
        // the old selection forward (ids can collide across tools), and probes
        // don't bleed into the new tool's providers.
        self.providers.clear();
        self.probes.clear();
        self.probing.clear();
        self.model_probes.clear();
        self.model_probing.clear();
        self.probe_round = ProbeRoundStats::default();
        self.model_probe_round = ModelProbeRoundStats::default();
        self.delete_confirm = None;
        self.direct_confirm = None;
        self.backups_picker = None;
        self.model_picker = None;
        self.model_list = None;
        self.tool_picker = None;
        self.message = None;
        self.selected = 0;
        self.reload(core);
    }

    pub fn select_tool(&mut self, core: &Core, idx: usize) {
        if let Some(&target) = self.visible_tools.get(idx) {
            self.switch_tool_to(core, target);
        }
    }

    fn tool_index(&self) -> usize {
        self.visible_tools
            .iter()
            .position(|t| *t == self.tool)
            .unwrap_or(0)
    }

    pub fn next_tool(&mut self, core: &Core) {
        let idx = self.tool_index();
        let n = self.visible_tools.len();
        self.switch_tool_to(core, self.visible_tools[(idx + 1) % n]);
    }

    pub fn prev_tool(&mut self, core: &Core) {
        let idx = self.tool_index();
        let n = self.visible_tools.len();
        self.switch_tool_to(core, self.visible_tools[(idx + n - 1) % n]);
    }

    pub fn selected_provider(&self) -> Option<&Provider> {
        self.providers.get(self.selected)
    }

    pub fn active_provider(&self) -> Option<&Provider> {
        self.providers.iter().find(|p| p.is_active)
    }

    /// Where the knob *should* rest for the current active provider.
    fn fader_target(&self) -> f32 {
        if is_local_url(self.active_provider().and_then(|p| p.base_url.as_deref())) {
            FADER_LOCAL
        } else {
            FADER_CLOUD
        }
    }

    /// True while the fader is mid-slide, a probe is in flight, the intro is
    /// running, or a switch flash is showing — the event loop uses this to
    /// shorten its poll timeout and keep repainting until every transient
    /// (including the flash clearing) has actually been rendered.
    pub fn is_animating(&self) -> bool {
        (self.fader_pos - self.fader_target()).abs() > 0.005
            || !self.probing.is_empty()
            || !self.model_probing.is_empty()
            || self.template_syncing
            || self.catalog_refreshing
            || self.intro_until.is_some()
            || self.flash_until.is_some()
    }

    /// 0.0 at open → 1.0 once the intro finishes. The header gradients use it
    /// to fade in from dark; it reads as 1.0 after the intro completes.
    pub fn intro_progress(&self) -> f32 {
        match self.intro_until {
            None => 1.0,
            Some(until) => {
                let remaining = until.saturating_duration_since(Instant::now());
                let elapsed = INTRO_DURATION.saturating_sub(remaining);
                (elapsed.as_secs_f32() / INTRO_DURATION.as_secs_f32()).clamp(0.0, 1.0)
            }
        }
    }

    /// Advance all time-based state: fader easing, spinner frame, flash expiry.
    pub fn tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
        let target = self.fader_target();
        let delta = target - self.fader_pos;
        // The opening glide eases more slowly than a mid-session switch, but
        // only until the user interacts — switches made during the intro
        // window must stay snappy.
        let factor = if self.intro_until.is_some() && !self.user_interacted {
            0.08
        } else {
            0.35
        };
        if delta.abs() > 0.005 {
            self.fader_pos += delta * factor;
        } else {
            self.fader_pos = target;
        }
        if self
            .flash_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.flash_until = None;
        }
        if self
            .intro_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.intro_until = None;
        }
    }

    pub fn spinner_glyph(&self) -> char {
        SPINNER[self.spinner_tick % SPINNER.len()]
    }

    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn is_adding(&self) -> bool {
        self.add.is_some()
    }

    pub fn is_configuring(&self) -> bool {
        self.config_edit.is_some()
    }

    pub fn is_model_mapping(&self) -> bool {
        self.model_map.is_some()
    }

    pub fn is_routing(&self) -> bool {
        self.routes_edit.is_some()
    }

    pub fn is_input_mode(&self) -> bool {
        self.is_editing()
            || self.is_adding()
            || self.is_configuring()
            || self.is_model_mapping()
            || self.is_routing()
    }

    pub fn active_screen(&self) -> ActiveScreen {
        if self.show_help {
            return ActiveScreen::Help;
        }
        self.underlying_screen()
    }

    /// Screen beneath the help overlay, used to render context-sensitive help.
    pub fn underlying_screen(&self) -> ActiveScreen {
        if self.delete_confirm.is_some() {
            return ActiveScreen::ConfirmDelete;
        }
        if self.direct_confirm.is_some() {
            return ActiveScreen::ConfirmDirect;
        }
        if self.backups_picker.is_some() {
            return ActiveScreen::Backups;
        }
        if self.edit.is_some() {
            return ActiveScreen::Edit;
        }
        if self.add.is_some() {
            return ActiveScreen::Add;
        }
        if self.config_edit.is_some() {
            return ActiveScreen::Config;
        }
        if self.explain_overlay.is_some() {
            return ActiveScreen::Explain;
        }
        if let Some(mm) = self.model_map.as_ref() {
            if mm.actions_menu.is_some() {
                return ActiveScreen::ActionsMenu;
            }
            if mm.suggest_overlay.is_some() {
                return ActiveScreen::Suggest;
            }
            if mm.unmatched_overlay.is_some() {
                return ActiveScreen::UnmatchedFix;
            }
            if mm.tab == ModelMapTab::Templates || mm.template_picker.is_some() {
                return ActiveScreen::TemplatePicker;
            }
            if mm.tab == ModelMapTab::Profiles || mm.profile_picker.is_some() {
                return ActiveScreen::ProfilePicker;
            }
            return ActiveScreen::ModelMap;
        }
        if self.routes_edit.is_some() {
            return ActiveScreen::Routes;
        }
        ActiveScreen::Main
    }

    pub fn open_help(&mut self) {
        self.show_help = true;
        self.help_scroll = 0;
    }

    pub fn help_scroll_down(&mut self) {
        self.help_scroll = self.help_scroll.saturating_add(1);
    }

    pub fn help_scroll_up(&mut self) {
        self.help_scroll = self.help_scroll.saturating_sub(1);
    }
}

/// Loopback or RFC1918 private range: these count as the "local" side of the
/// fader; everything else (and official login, None) is the cloud side.
pub fn is_local_url(base_url: Option<&str>) -> bool {
    let Some(url) = base_url else {
        return false;
    };
    let Some((host, _)) = probe_target(url) else {
        return false;
    };
    is_loopback_or_private(&host)
}

fn is_loopback_or_private(host: &str) -> bool {
    if host == "localhost" || host == "::1" {
        return true;
    }
    // `parse::<u8>` must be explicit: on Windows, crossterm pulls in
    // `encode_unicode`, whose extra `FromIterator<u8>` impls make the
    // inferred collect target ambiguous (E0283/E0284).
    let octets: Vec<u8> = host
        .split('.')
        .filter_map(|s| s.parse::<u8>().ok())
        .collect();
    if octets.len() != 4 {
        return false;
    }
    match octets.as_slice() {
        [127, ..] => true,
        [10, ..] => true,
        [192, 168, ..] => true,
        [172, b, ..] if (16..=31).contains(b) => true,
        _ => false,
    }
}

pub use xfade_core::service::{probe_latency, probe_target};

mod forms;
mod model_list;
mod picker;
mod providers;
mod routing;
mod tool_picker;

pub use model_list::ModelListState;
pub use picker::{ModelPickerState, ModelPickerTarget, PickerRow};
pub use tool_picker::ToolPickerState;

#[cfg(test)]
mod tests;
