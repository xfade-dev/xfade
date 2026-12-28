import { describe, it, expect, vi, beforeEach } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, _args?: unknown) => Promise.resolve(cmd)),
}));

import { invoke } from "@tauri-apps/api/core";
import {
  listProviders,
  addProvider,
  useProvider,
  isToolDirect,
  getConfig,
  setConfig,
  getToolTabs,
  setToolTabs,
  getProxyFlags,
  setProxyFlags,
  proxyStart,
  proxyRestart,
  setRoutes,
  probeProviderLatency,
  probeProviderModels,
  probeModelsAdhoc,
  getModelMap,
  setModelMapping,
  removeModelMapping,
  setModelsMerge,
  listModelMapTemplates,
  syncModelMapTemplates,
  previewModelMapTemplate,
  applyModelMapTemplate,
  listModelMapProfiles,
  saveModelMapProfile,
  switchModelMapProfile,
  deleteModelMapProfile,
  securityDoctor,
  securityDoctorFix,
  getRoutingMatrix,
  explainRoute,
  getToolRoutes,
  setToolRoutes,
  buildPresetPlan,
  suggestRoutePlan,
  previewRoutePlan,
  commitRoutePlan,
  undoRouteChange,
  refreshProviderCatalog,
  listModelOverrides,
  listModelCandidates,
  stats,
} from "./api";

describe("api", () => {
  beforeEach(() => vi.clearAllMocks());

  it("listProviders calls invoke list_providers", async () => {
    const r = await listProviders();
    expect(r).toBe("list_providers");
  });

  it("addProvider calls invoke add_provider", async () => {
    const r = await addProvider({
      id: "x",
      tool: "codex",
      base_url: "http://u",
      key: "k",
      protocol: "chat",
    });
    expect(r).toBe("add_provider");
  });

  it("useProvider passes direct flag and isToolDirect calls is_tool_direct", async () => {
    expect(await useProvider("claude", "ds", true)).toBe("use_provider");
    expect(await isToolDirect("claude")).toBe("is_tool_direct");
  });

  it("config and proxy flags wrappers call expected commands", async () => {
    expect(await getConfig()).toBe("get_config");
    expect(
      await setConfig({ ttft_timeout_secs: 120, idle_timeout_secs: 75 })
    ).toBe("set_config");
    expect(invoke).toHaveBeenLastCalledWith("set_config", {
      input: { ttft_timeout_secs: 120, idle_timeout_secs: 75 },
    });
    expect(await getToolTabs()).toBe("get_tool_tabs");
    await setToolTabs(["claude", "cline"]);
    expect(invoke).toHaveBeenLastCalledWith("set_tool_tabs", {
      visibleTools: ["claude", "cline"],
    });
    await setToolTabs(null);
    expect(invoke).toHaveBeenLastCalledWith("set_tool_tabs", {
      visibleTools: null,
    });
    expect(await getProxyFlags()).toBe("get_proxy_flags");
    expect(
      await setProxyFlags({ smart_enabled: true, failover_4xx: true })
    ).toBe("set_proxy_flags");
    expect(invoke).toHaveBeenLastCalledWith("set_proxy_flags", {
      input: { smart_enabled: true, failover_4xx: true },
    });
  });

  it("proxyStart and proxyRestart call expected commands", async () => {
    expect(await proxyStart("127.0.0.1", 24860, null)).toBe("proxy_start");
    expect(await proxyRestart()).toBe("proxy_restart");
  });

  it("setRoutes passes route_models", async () => {
    expect(await setRoutes(["ds"], null, "chat", { ds: "deepseek-chat" })).toBe("set_routes");
  });

  it("probing wrappers call expected commands", async () => {
    expect(await probeProviderLatency("codex", "ds")).toBe("probe_provider_latency");
    expect(await probeProviderModels("codex", "ds")).toBe("probe_provider_models");
    expect(await probeModelsAdhoc("https://api.example.com", "sk-1", "chat")).toBe(
      "probe_models_adhoc"
    );
  });

  it("model map wrappers call expected commands", async () => {
    expect(await getModelMap()).toBe("get_model_map");
    expect(await setModelMapping("sonnet", "ds", "deepseek-chat")).toBe("set_model_mapping");
    expect(await removeModelMapping("sonnet", "ds")).toBe("remove_model_mapping");
    expect(await setModelsMerge(true)).toBe("set_models_merge");
    expect(await listModelMapTemplates()).toBe("list_model_map_templates");
    expect(await syncModelMapTemplates()).toBe("sync_model_map_templates");
    expect(await syncModelMapTemplates("https://example.com/t.json", true)).toBe(
      "sync_model_map_templates"
    );
    expect(invoke).toHaveBeenLastCalledWith("sync_model_map_templates", {
      url: "https://example.com/t.json",
      dryRun: true,
    });
    expect(await previewModelMapTemplate("claude-code-standard", "ds", true)).toBe(
      "preview_model_map_template"
    );
    expect(
      await applyModelMapTemplate(
        [{ alias: "sonnet", provider_id: "ds", upstream_model: "deepseek-chat" }],
        true
      )
    ).toBe("apply_model_map_template");
    expect(
      await applyModelMapTemplate(
        [{ alias: "sonnet", provider_id: "ds", upstream_model: "deepseek-chat" }],
        false,
        "claude",
        "claude-code-standard"
      )
    ).toBe("apply_model_map_template");
    expect(invoke).toHaveBeenLastCalledWith("apply_model_map_template", {
      entries: [{ alias: "sonnet", provider_id: "ds", upstream_model: "deepseek-chat" }],
      replace: false,
      tool: "claude",
      templateId: "claude-code-standard",
    });
    expect(await listModelMapProfiles()).toBe("list_model_map_profiles");
    expect(await saveModelMapProfile("daily", "desc")).toBe("save_model_map_profile");
    expect(await switchModelMapProfile("daily", true)).toBe("switch_model_map_profile");
    expect(await deleteModelMapProfile("daily")).toBe("delete_model_map_profile");
  });

  it("security doctor wrappers call expected commands", async () => {
    expect(await securityDoctor()).toBe("security_doctor");
    expect(await securityDoctorFix()).toBe("security_doctor_fix");
  });

  it("tier routing v2 wrappers call expected commands", async () => {
    expect(await getRoutingMatrix("claude")).toBe("get_routing_matrix");
    expect(await explainRoute("claude", "claude-sonnet-5-5[1m]")).toBe("explain_route");
    expect(await getToolRoutes("claude")).toBe("get_tool_routes");
    expect(await setToolRoutes("claude", ["devops"], null, "chat")).toBe("set_tool_routes");
    expect(await buildPresetPlan("claude-code-standard", "claude", "devops")).toBe(
      "build_preset_plan"
    );
    expect(await suggestRoutePlan("claude", "cost_first")).toBe("suggest_route_plan");
    expect(await undoRouteChange("claude")).toBe("undo_route_change");
    expect(await refreshProviderCatalog()).toBe("refresh_provider_catalog");
    expect(await listModelOverrides("claude")).toBe("list_model_overrides");
    expect(await listModelCandidates("p1")).toBe("list_model_candidates");
    expect(invoke).toHaveBeenLastCalledWith("list_model_candidates", {
      providerId: "p1",
      tool: null,
    });
    expect(await listModelCandidates("p1", "claude")).toBe("list_model_candidates");
    expect(invoke).toHaveBeenLastCalledWith("list_model_candidates", {
      providerId: "p1",
      tool: "claude",
    });
    expect(await listModelCandidates()).toBe("list_model_candidates");
    expect(invoke).toHaveBeenLastCalledWith("list_model_candidates", {
      providerId: null,
      tool: null,
    });
    const dummyPlan = {
      plan_version: 1,
      tool: "claude",
      scope: { kind: "partial_upsert" as const },
      origin: { kind: "manual" as const },
      cell_ops: [],
      override_ops: [],
      rationale: [],
    };
    expect(await previewRoutePlan(dummyPlan)).toBe("preview_route_plan");
    expect(await commitRoutePlan(dummyPlan)).toBe("commit_route_plan");
  });

  it("stats calls invoke stats", async () => {
    const r = await stats("2026-01-01T00:00:00Z", "Provider");
    expect(r).toBe("stats");
  });
});
