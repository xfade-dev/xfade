export type ToolKind =
  | "claude"
  | "codex"
  | "opencode"
  | "pi"
  | "omp"
  | "aider"
  | "cline"
  | "hermes"
  | "openclaw"
  | "agy";

export type ProviderProtocol = "chat" | "messages" | "responses" | "gemini";

export interface Provider {
  id: string;
  tool: ToolKind;
  base_url: string | null;
  key_ref: string;
  protocol?: ProviderProtocol | null;
  extra: unknown;
  is_active: boolean;
}

export interface PresetDto {
  id: string;
  label: string;
  base_url: string | null;
  extra: unknown;
  is_official: boolean;
}

export interface CircuitDto {
  provider_id: string;
  fails: number;
  cooldown_remaining_secs: number | null;
  state?: "Closed" | "Open" | "HalfOpen";
}

export interface ProxyStatus {
  running: boolean;
  managed: boolean;
  port: number | null;
  host: string | null;
  auth_enabled: boolean;
  auth_error?: boolean;
  circuits: CircuitDto[];
}

export interface ProxyFlagsDto {
  smart_enabled: boolean;
  failover_4xx: boolean;
  handover_auto_inject: boolean;
  routing_v2_exec: boolean;
}

export interface ProxyFlagsInput {
  smart_enabled?: boolean | null;
  failover_4xx?: boolean | null;
  handover_auto_inject?: boolean | null;
  routing_v2_exec?: boolean | null;
}

export interface RoutesDto {
  routes: string[];
  model_override: string | null;
  target_protocol: string;
  route_models?: Record<string, string>;
}

export interface ModelMappingDto {
  alias: string;
  provider_id: string;
  upstream_model: string;
}

export interface ModelMapDto {
  mappings: ModelMappingDto[];
  models_merge: boolean;
}

export type ModelTier = "flagship" | "balanced" | "fast" | "aux";
export type MatchSource = "probe_exact" | "probe_tier" | "fallback" | "unmatched";

export interface ModelMapTemplateDto {
  id: string;
  name: string;
  description: string;
  client_tool: ToolKind | null;
  rule_count: number;
}

export interface ResolvedTemplateRule {
  client_alias: string;
  provider_id: string;
  upstream_model: string;
  tier: ModelTier;
  match_source: MatchSource;
}

export interface TemplatePreviewDto {
  rules: ResolvedTemplateRule[];
  discovered_models: string[];
  probe_error: string | null;
}

export type TemplateSyncSource = "open_router_catalog" | "remote_manifest";

export interface TemplateSyncDto {
  source_url: string;
  source_kind: TemplateSyncSource;
  templates_updated: number;
  models_inspected: number;
  output_path: string;
}

export type RouteSource = "manual" | "preset" | "probe" | "ai";
export type SuggestStrategy = "quality_first" | "cost_first" | "local_fast_cloud_flagship";

export interface MatrixCellView {
  tier: ModelTier;
  provider_id: string;
  upstream_model: string;
  priority: number | null;
  source: RouteSource;
  in_catalog: boolean;
  circuit_open: boolean | null;
}

export interface RedundantOverride {
  tool: string;
  client_model: string;
  provider_id: string;
  upstream_model: string;
  covered_by_tier: ModelTier;
}

export interface UnmatchedModelSummary {
  model: string;
  count: number;
}

export interface RoutingMatrixView {
  tool: string;
  provider_order: string[];
  cells: MatrixCellView[];
  override_count: number;
  redundant_overrides: RedundantOverride[];
  recent_unmatched: UnmatchedModelSummary[];
  catalog_fetched_at: number | null;
  latest_undo_snapshot_id: string | null;
}

export type ModelCandidateSource = "catalog" | "history" | "configured";

export interface ModelCandidateDto {
  id: string;
  source: ModelCandidateSource;
  context_window: number | null;
}

export interface ModelOverrideRow {
  tool: string;
  client_model: string;
  provider_id: string;
  upstream_model: string;
  priority: number | null;
  source: RouteSource;
  updated_at: number;
}

export interface RouteCandidate {
  provider_id: string;
  upstream_model: string;
  effective_priority: number;
  source: RouteSource;
  circuit_open: boolean | null;
  in_catalog: boolean;
}

export interface ResolvedRoute {
  tool: string;
  normalized: {
    raw: string;
    canonical: string;
    min_context: number | null;
    inferred_tier: ModelTier | null;
  };
  matched_layer:
    | { kind: "exact_override" }
    | { kind: "normalized_override" }
    | { kind: "tier"; tier: ModelTier; fallback_global_tool: boolean }
    | { kind: "passthrough" };
  candidates: RouteCandidate[];
  sticky_locked: boolean;
  trace: { stage: string; detail: string }[];
}

export type ExecMode = "matrix_authoritative" | "legacy";

export type ExcludeReason =
  | "not_in_matrix"
  | "not_registered"
  | "circuit_open"
  | "global_row_outside_tool_routes"
  | "outside_tool_routes";

export interface ExcludedRoute {
  provider_id: string;
  reason: ExcludeReason;
}

export interface ExecutionRouteEntry {
  route_id: string;
  tool: ToolKind;
  model_override: string | null;
  tier: string;
}

export interface ExplainResult {
  mode: ExecMode;
  entries: ExecutionRouteEntry[];
  excluded: ExcludedRoute[];
  resolved: ResolvedRoute | null;
}

export interface RoutePlan {
  plan_version: number;
  tool: string;
  scope:
    | { kind: "partial_upsert" }
    | { kind: "scoped_replace"; tiers: ModelTier[]; providers: string[] }
    | { kind: "replace_all_tool" };
  origin:
    | { kind: "preset"; preset_id: string }
    | { kind: "manual" }
    | { kind: "undo" }
    | { kind: "auto_rule"; strategy: string }
    | { kind: "ai_assisted"; model: string; prompt: string | null };
  cell_ops: Array<
    | {
        op: "upsert";
        tier: ModelTier;
        provider_id: string;
        upstream_model: string;
        priority: number | null;
        weight: number | null;
      }
    | { op: "remove"; tier: ModelTier; provider_id: string }
  >;
  override_ops: Array<
    | {
        op: "upsert";
        client_model: string;
        provider_id: string;
        upstream_model: string;
        priority: number | null;
      }
    | { op: "remove"; client_model: string; provider_id: string }
  >;
  rationale: { target: string; reason: string; confidence: number }[];
}

export interface CellDiffEntry {
  tier: ModelTier;
  provider_id: string;
  action:
    | { action: "add"; after: string; priority: number | null }
    | {
        action: "update";
        before: string;
        after: string;
        before_priority: number | null;
        after_priority: number | null;
      }
    | { action: "remove"; before: string }
    | { action: "kept_manual"; current: string; skipped_proposed: string }
    | { action: "unchanged"; current: string };
}

export interface ValidationIssue {
  severity: "error" | "warning";
  code: string;
  target: string;
  message: string;
}

export interface ImpactReport {
  window_days: number;
  replayed_requests: number;
  unmatched_before: number;
  unmatched_after: number;
  estimated_cost_usd_before: number;
  estimated_cost_usd_after: number;
  high_risk_changes: number;
}

export interface PlanPreview {
  tool: string;
  cell_diffs: CellDiffEntry[];
  override_diffs_count: number;
  issues: ValidationIssue[];
  impact: ImpactReport | null;
  can_commit: boolean;
}

export interface CommitReceipt {
  undo_snapshot_id: string;
  applied_cells: number;
  skipped_manual_cells: number;
}

export interface ProviderCatalogStatus {
  provider_id: string;
  models_count: number;
  error: string | null;
}

export interface CatalogRefreshReport {
  total_models: number;
  providers: ProviderCatalogStatus[];
}

export interface ModelMapProfileDto {
  name: string;
  description: string;
  rule_count: number;
  is_active: boolean;
  updated_at: string;
}

export type TrustState = "Guarded" | "Direct" | "Exposed";
export type CheckStatus = "Pass" | "Warn" | "Fail";

export interface SecurityCheckItem {
  name: string;
  status: CheckStatus;
  details: string;
  fixable: boolean;
}

export interface ToolTrustReport {
  tool: ToolKind;
  trust: TrustState;
  summary: string;
}

export interface SecurityDoctorReport {
  overall_trust: TrustState;
  tool_trust: ToolTrustReport[];
  checks: SecurityCheckItem[];
}

export interface StatsRow {
  group: string;
  requests: number;
  prompt_tokens: number;
  completion_tokens: number;
  cached_prompt_tokens?: number;
  cache_write_tokens?: number;
  cost_usd_micros?: number;
  errors: number;
  avg_duration_ms: number;
}

export interface RequestLog {
  ts: string;
  endpoint: string;
  model: string | null;
  provider_id: string;
  tool: string;
  status: number;
  prompt_tokens: number;
  completion_tokens: number;
  cached_prompt_tokens?: number;
  cache_write_tokens?: number;
  duration_ms: number;
  error: string | null;
  session_id?: string | null;
  cost_usd_micros?: number;
  route_match_status?: string;
  matched_tier?: string;
  match_layer?: string;
}

export interface AddProviderInput {
  id: string;
  tool: ToolKind;
  base_url: string | null;
  key: string | null;
  protocol?: ProviderProtocol | null;
  extra?: unknown;
  /** Official login; when false, empty base URL / model inherit global defaults. */
  official?: boolean;
}

export interface UpdateProviderInput {
  id: string;
  tool: ToolKind;
  base_url: string | null;
  key: string | null;
  protocol?: ProviderProtocol | null;
  extra?: unknown;
}

export type StatsGroupBy = "Provider" | "Model" | "Session";

export interface ConfigDto {
  secrets: string;
  base_url: string | null;
  model: string | null;
  api: string | null;
  api_key: string | null;
  keychain_allow_all: boolean;
  require_client_token: boolean;
  ttft_timeout_secs?: number | null;
  idle_timeout_secs?: number | null;
}

export interface ToolTabsDto {
  visible_tools: string[] | null;
  resolved_visible_tools: ToolKind[];
  default_tool: ToolKind;
}

export interface ConfigInput {
  secrets?: string | null;
  base_url?: string | null;
  model?: string | null;
  api?: string | null;
  api_key?: string | null;
  keychain_allow_all?: boolean | null;
  require_client_token?: boolean | null;
  ttft_timeout_secs?: number | null;
  idle_timeout_secs?: number | null;
}
