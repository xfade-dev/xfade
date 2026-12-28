import { invoke } from "@tauri-apps/api/core";
import type {
  AddProviderInput,
  CatalogRefreshReport,
  CommitReceipt,
  ConfigDto,
  ConfigInput,
  ExplainResult,
  ModelCandidateDto,
  ModelMapDto,
  ModelMapProfileDto,
  ModelMapTemplateDto,
  ModelMappingDto,
  ModelOverrideRow,
  PlanPreview,
  PresetDto,
  Provider,
  ProviderProtocol,
  ProxyFlagsDto,
  ProxyFlagsInput,
  ProxyStatus,
  RequestLog,
  ResolvedRoute,
  RoutePlan,
  RoutesDto,
  RoutingMatrixView,
  SecurityDoctorReport,
  StatsGroupBy,
  StatsRow,
  SuggestStrategy,
  TemplatePreviewDto,
  TemplateSyncDto,
  ToolKind,
  ToolTabsDto,
  UpdateProviderInput,
} from "./types";

export const listProviders = (tool?: ToolKind) =>
  invoke<Provider[]>("list_providers", { tool: tool ?? null });

export const addProvider = (input: AddProviderInput) =>
  invoke<void>("add_provider", { input });

export const updateProvider = (input: UpdateProviderInput) =>
  invoke<void>("update_provider", { input });

export const removeProvider = (tool: ToolKind, id: string) =>
  invoke<void>("remove_provider", { tool, id });

export const useProvider = (tool: ToolKind, id: string, direct = false) =>
  invoke<void>("use_provider", { tool, id, direct });

export const isToolDirect = (tool: ToolKind) =>
  invoke<boolean>("is_tool_direct", { tool });

export const currentProvider = (tool: ToolKind) =>
  invoke<Provider | null>("current_provider", { tool });

export const listPresets = (tool: ToolKind) =>
  invoke<PresetDto[]>("list_presets", { tool });

export const importProvider = (tool: ToolKind) =>
  invoke<Provider | null>("import_provider", { tool });

export const listBackups = (tool: ToolKind) =>
  invoke<string[]>("list_backups", { tool });

export const restoreBackup = (tool: ToolKind, path: string) =>
  invoke<void>("restore_backup", { tool, path });

export const getConfig = () => invoke<ConfigDto>("get_config");

export const setConfig = (input: ConfigInput) =>
  invoke<ConfigDto>("set_config", { input });

export const getToolTabs = () => invoke<ToolTabsDto>("get_tool_tabs");

export const setToolTabs = (visibleTools: ToolKind[] | null) =>
  invoke<ToolTabsDto>("set_tool_tabs", { visibleTools });

export const getProxyFlags = () => invoke<ProxyFlagsDto>("get_proxy_flags");

export const setProxyFlags = (input: ProxyFlagsInput) =>
  invoke<ProxyFlagsDto>("set_proxy_flags", { input });

export const proxyStart = (host: string, port: number, authToken: string | null) =>
  invoke<ProxyStatus>("proxy_start", { host, port, authToken });

export const proxyStop = () => invoke<ProxyStatus>("proxy_stop");

export const proxyRestart = () => invoke<ProxyStatus>("proxy_restart");

export const proxyStatus = () => invoke<ProxyStatus>("proxy_status");

export const getRoutes = () => invoke<RoutesDto | null>("get_routes");

export const setRoutes = (
  routes: string[],
  modelOverride: string | null,
  targetProtocol: string,
  routeModels?: Record<string, string>
) =>
  invoke<void>("set_routes", {
    routes,
    modelOverride,
    targetProtocol,
    routeModels: routeModels ?? null,
  });

export const clearRoutes = () => invoke<void>("clear_routes");

export const getToolRoutes = (tool: string) =>
  invoke<RoutesDto | null>("get_tool_routes", { tool });

export const setToolRoutes = (
  tool: string,
  routes: string[],
  modelOverride: string | null,
  targetProtocol: string
) =>
  invoke<void>("set_tool_routes", {
    tool,
    routes,
    modelOverride,
    targetProtocol,
  });

export const stats = (since: string, by: StatsGroupBy) =>
  invoke<StatsRow[]>("stats", { since, by });

export const recentLogs = (limit: number) =>
  invoke<RequestLog[]>("recent_logs", { limit });

export const probeProviderLatency = (tool: ToolKind, id: string) =>
  invoke<number | null>("probe_provider_latency", { tool, id });

export const probeProviderModels = (
  tool: ToolKind,
  id: string,
  overrides?: {
    baseUrl?: string | null;
    apiKey?: string | null;
    protocol?: ProviderProtocol | null;
  }
) =>
  invoke<string[]>(
    "probe_provider_models",
    overrides
      ? {
          tool,
          id,
          baseUrl: overrides.baseUrl ?? null,
          apiKey: overrides.apiKey ?? null,
          protocol: overrides.protocol ?? null,
        }
      : { tool, id }
  );

export const probeModelsAdhoc = (
  baseUrl: string,
  apiKey: string | null,
  protocol: ProviderProtocol | null
) => invoke<string[]>("probe_models_adhoc", { baseUrl, apiKey, protocol });

export const getModelMap = () => invoke<ModelMapDto>("get_model_map");

export const setModelMapping = (alias: string, providerId: string, upstreamModel: string) =>
  invoke<void>("set_model_mapping", { alias, providerId, upstreamModel });

export const removeModelMapping = (alias: string, providerId?: string) =>
  invoke<void>("remove_model_mapping", { alias, providerId: providerId ?? null });

export const setModelsMerge = (enabled: boolean) =>
  invoke<void>("set_models_merge", { enabled });

export const listModelMapTemplates = () =>
  invoke<ModelMapTemplateDto[]>("list_model_map_templates");

export const syncModelMapTemplates = (url?: string, dryRun = false) =>
  invoke<TemplateSyncDto>("sync_model_map_templates", {
    url: url ?? null,
    dryRun,
  });

export const previewModelMapTemplate = (
  templateId: string,
  providerId: string,
  probe = true
) =>
  invoke<TemplatePreviewDto>("preview_model_map_template", {
    templateId,
    providerId,
    probe,
  });

export const applyModelMapTemplate = (
  entries: ModelMappingDto[],
  replace: boolean,
  tool?: string,
  templateId?: string
) =>
  invoke<number>(
    "apply_model_map_template",
    tool !== undefined || templateId !== undefined
      ? { entries, replace, tool: tool ?? null, templateId: templateId ?? null }
      : { entries, replace }
  );

export const listModelMapProfiles = () =>
  invoke<ModelMapProfileDto[]>("list_model_map_profiles");

export const saveModelMapProfile = (name: string, description?: string) =>
  invoke<void>("save_model_map_profile", { name, description: description ?? null });

export const switchModelMapProfile = (name: string, replace: boolean) =>
  invoke<number>("switch_model_map_profile", { name, replace });

export const deleteModelMapProfile = (name: string) =>
  invoke<boolean>("delete_model_map_profile", { name });

export const securityDoctor = () => invoke<SecurityDoctorReport>("security_doctor");

export const securityDoctorFix = () => invoke<string[]>("security_doctor_fix");

export const getRoutingMatrix = (tool: string) =>
  invoke<RoutingMatrixView>("get_routing_matrix", { tool });

export const explainRoute = (tool: string, rawModel: string) =>
  invoke<ExplainResult>("explain_route", { tool, rawModel });

export const buildPresetPlan = (
  presetId: string,
  tool: string,
  providerId?: string,
  replace = false,
  replaceAll = false
) =>
  invoke<RoutePlan>("build_preset_plan", {
    presetId,
    tool,
    providerId: providerId ?? null,
    replace,
    replaceAll,
  });

export const suggestRoutePlan = (tool: string, strategy: SuggestStrategy) =>
  invoke<RoutePlan>("suggest_route_plan", { tool, strategy });

export const previewRoutePlan = (plan: RoutePlan, forceOverwriteManual = false) =>
  invoke<PlanPreview>("preview_route_plan", { plan, forceOverwriteManual });

export const commitRoutePlan = (plan: RoutePlan, forceOverwriteManual = false) =>
  invoke<CommitReceipt>("commit_route_plan", { plan, forceOverwriteManual });

export const undoRouteChange = (tool: string, snapshotId?: string) =>
  invoke<CommitReceipt>("undo_route_change", { tool, snapshotId: snapshotId ?? null });

export const refreshProviderCatalog = (providerId?: string) =>
  invoke<CatalogRefreshReport>("refresh_provider_catalog", { providerId: providerId ?? null });

export const listModelOverrides = (tool?: string) =>
  invoke<ModelOverrideRow[]>("list_model_overrides", { tool: tool ?? null });

export const listModelCandidates = (providerId?: string, tool?: string) =>
  invoke<ModelCandidateDto[]>("list_model_candidates", {
    providerId: providerId ?? null,
    tool: tool ?? null,
  });
