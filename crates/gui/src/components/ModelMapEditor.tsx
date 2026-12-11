import { useCallback, useEffect, useRef, useState } from "react";
import type {
  ExplainResult,
  MatrixCellView,
  ModelMapProfileDto,
  ModelMapTemplateDto,
  ModelMappingDto,
  ModelOverrideRow,
  ModelTier,
  PlanPreview,
  ResolvedRoute,
  RoutePlan,
  RoutingMatrixView,
  SuggestStrategy,
} from "../types";
import {
  buildPresetPlan,
  commitRoutePlan,
  deleteModelMapProfile,
  explainRoute,
  getModelMap,
  getRoutingMatrix,
  listModelMapProfiles,
  listModelMapTemplates,
  listModelOverrides,
  previewRoutePlan,
  refreshProviderCatalog,
  removeModelMapping,
  saveModelMapProfile,
  setModelsMerge,
  suggestRoutePlan,
  switchModelMapProfile,
  undoRouteChange,
} from "../api";
import { createRequestGate, formatCellDiffAction } from "../requestGuard";
import { useConfirm } from "./ConfirmDialog";
import { useToast } from "./Toast";

const TOOLS = [
  "claude",
  "codex",
  "opencode",
  "pi",
  "omp",
  "aider",
  "cline",
  "hermes",
  "openclaw",
  "agy",
  "*",
];
const TIERS: ModelTier[] = ["flagship", "balanced", "fast", "aux"];

function tierDisplayLabel(tool: string, tier: ModelTier): string {
  if (tool === "claude" || tool === "claude-code") {
    switch (tier) {
      case "flagship":
        return "Opus";
      case "balanced":
        return "Sonnet";
      case "fast":
        return "Haiku";
      case "aux":
        return "Aux";
    }
  }
  switch (tier) {
    case "flagship":
      return "Flagship";
    case "balanced":
      return "Balanced";
    case "fast":
      return "Fast";
    case "aux":
      return "Aux";
  }
}

function formatCatalogAge(ts: number | null): string {
  if (!ts) return "never";
  const diffSec = Math.max(0, Math.floor(Date.now() / 1000) - ts);
  if (diffSec < 60) return `${diffSec}s ago`;
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
  return `${Math.floor(diffSec / 86400)}d ago`;
}

export default function ModelMapEditor() {
  const { showToast } = useToast();
  const confirm = useConfirm();
  const [tool, setTool] = useState("claude");
  const [matrix, setMatrix] = useState<RoutingMatrixView | null>(null);
  const [overrides, setOverrides] = useState<ModelOverrideRow[]>([]);
  const [legacyMappings, setLegacyMappings] = useState<ModelMappingDto[]>([]);
  const [profiles, setProfiles] = useState<ModelMapProfileDto[]>([]);
  const [newProfileName, setNewProfileName] = useState("");
  const [profileReplace, setProfileReplace] = useState(false);
  const [profileBusy, setProfileBusy] = useState(false);
  const [modelsMerge, setModelsMergeState] = useState(false);
  const [refreshingCatalog, setRefreshingCatalog] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);

  // Cell editor modal
  const [editCell, setEditCell] = useState<{
    tier: ModelTier;
    providerId: string;
    upstreamModel: string;
    priority: string;
  } | null>(null);

  // Plan Drawer (Preset or L1 Suggest)
  const [planDrawerOpen, setPlanDrawerOpen] = useState(false);
  const [planMode, setPlanMode] = useState<"preset" | "suggest">("preset");
  const [templates, setTemplates] = useState<ModelMapTemplateDto[]>([]);
  const [presetId, setPresetId] = useState("claude-code-standard");
  const [presetProvider, setPresetProvider] = useState("*");
  const [presetReplace, setPresetReplace] = useState(false);
  const [presetReplaceAll, setPresetReplaceAll] = useState(false);
  const [strategy, setStrategy] = useState<SuggestStrategy>("cost_first");
  const [activePlan, setActivePlan] = useState<RoutePlan | null>(null);
  const [planPreview, setPlanPreview] = useState<PlanPreview | null>(null);
  const [forceManual, setForceManual] = useState(false);
  const [committing, setCommitting] = useState(false);

  // Live Explain
  const [explainQuery, setExplainQuery] = useState("claude-sonnet-5-5[1m]");
  const [explainResult, setExplainResult] = useState<ExplainResult | null>(null);

  const loadGate = useRef(createRequestGate());
  const previewGate = useRef(createRequestGate());

  const load = useCallback(() => {
    const seq = loadGate.current.next();
    Promise.all([
      getRoutingMatrix(tool),
      listModelOverrides(tool),
      getModelMap(),
      listModelMapProfiles().catch(() => [] as ModelMapProfileDto[]),
    ])
      .then(([mat, ovs, mm, profs]) => {
        if (!loadGate.current.isCurrent(seq)) return;
        setMatrix(mat);
        setOverrides(ovs);
        setLegacyMappings(mm.mappings);
        setModelsMergeState(mm.models_merge);
        setProfiles(profs);
      })
      .catch((e) => {
        if (loadGate.current.isCurrent(seq)) showToast(String(e), "error");
      });
  }, [tool, showToast]);

  useEffect(() => {
    load();
  }, [load]);

  const handleRefreshCatalog = async () => {
    setRefreshingCatalog(true);
    try {
      const report = await refreshProviderCatalog();
      await load();
      const failed = report.providers.filter((p) => p.error);
      if (failed.length > 0) {
        showToast(
          `Refreshed ${report.total_models} catalog model(s); ${failed.length} provider(s) failed (${failed.map((p) => `${p.provider_id}: ${p.error}`).join("; ")})`,
          "error"
        );
      } else {
        showToast(`Refreshed ${report.total_models} catalog model(s)`, "success");
      }
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setRefreshingCatalog(false);
    }
  };

  const handleExplain = async () => {
    if (!explainQuery.trim()) return;
    try {
      const res = await explainRoute(tool, explainQuery);
      setExplainResult(res);
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const handleUndo = async () => {
    try {
      const res = await undoRouteChange(tool);
      await load();
      showToast(`Restored ${res.applied_cells} cell(s) from undo snapshot`, "success");
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const openPresetDrawer = async () => {
    setPlanMode("preset");
    setPlanDrawerOpen(true);
    const seq = previewGate.current.next();
    try {
      const list = templates.length > 0 ? templates : await listModelMapTemplates();
      if (!previewGate.current.isCurrent(seq)) return;
      setTemplates(list);
      const nextId = list.some((t) => t.id === presetId) ? presetId : list[0]?.id ?? "";
      setPresetId(nextId);
      if (nextId) {
        const plan = await buildPresetPlan(
          nextId,
          tool,
          presetProvider,
          presetReplace,
          presetReplaceAll
        );
        const prev = await previewRoutePlan(plan, forceManual);
        if (!previewGate.current.isCurrent(seq)) return;
        setActivePlan(plan);
        setPlanPreview(prev);
      }
    } catch (e) {
      if (previewGate.current.isCurrent(seq)) showToast(String(e), "error");
    }
  };

  const openSuggestDrawer = async (nextStrat = strategy) => {
    setPlanMode("suggest");
    setPlanDrawerOpen(true);
    const seq = previewGate.current.next();
    try {
      const plan = await suggestRoutePlan(tool, nextStrat);
      const prev = await previewRoutePlan(plan, forceManual);
      if (!previewGate.current.isCurrent(seq)) return;
      setActivePlan(plan);
      setPlanPreview(prev);
    } catch (e) {
      if (previewGate.current.isCurrent(seq)) showToast(String(e), "error");
    }
  };

  const updatePresetPreview = async (
    nextPresetId: string,
    nextProvider: string,
    nextReplace: boolean,
    nextReplaceAll: boolean,
    nextForceManual: boolean
  ) => {
    const seq = previewGate.current.next();
    try {
      const plan = await buildPresetPlan(
        nextPresetId,
        tool,
        nextProvider,
        nextReplace,
        nextReplaceAll
      );
      const prev = await previewRoutePlan(plan, nextForceManual);
      if (!previewGate.current.isCurrent(seq)) return;
      setActivePlan(plan);
      setPlanPreview(prev);
    } catch (e) {
      if (previewGate.current.isCurrent(seq)) showToast(String(e), "error");
    }
  };

  const handleCommitPlan = async () => {
    if (!activePlan) return;
    setCommitting(true);
    try {
      const receipt = await commitRoutePlan(activePlan, forceManual);
      setPlanDrawerOpen(false);
      await load();
      showToast(
        `Applied ${receipt.applied_cells} cell(s) (skipped ${receipt.skipped_manual_cells} manual) · undo: ${receipt.undo_snapshot_id}`,
        "success"
      );
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setCommitting(false);
    }
  };

  const saveCell = async () => {
    if (!editCell || !editCell.upstreamModel.trim()) return;
    const prio = editCell.priority.trim() ? Number(editCell.priority.trim()) : null;
    const plan: RoutePlan = {
      plan_version: 1,
      tool,
      scope: { kind: "partial_upsert" },
      origin: { kind: "manual" },
      cell_ops: [
        {
          op: "upsert",
          tier: editCell.tier,
          provider_id: editCell.providerId,
          upstream_model: editCell.upstreamModel.trim(),
          priority: Number.isFinite(prio) ? prio : null,
          weight: null,
        },
      ],
      override_ops: [],
      rationale: [],
    };
    try {
      await commitRoutePlan(plan, true);
      setEditCell(null);
      await load();
      showToast("Cell updated (manual)", "success");
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const removeCell = async () => {
    if (!editCell) return;
    const plan: RoutePlan = {
      plan_version: 1,
      tool,
      scope: { kind: "partial_upsert" },
      origin: { kind: "manual" },
      cell_ops: [
        {
          op: "remove",
          tier: editCell.tier,
          provider_id: editCell.providerId,
        },
      ],
      override_ops: [],
      rationale: [],
    };
    try {
      await commitRoutePlan(plan, true);
      setEditCell(null);
      await load();
      showToast("Cell removed", "success");
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const handleSaveProfile = async () => {
    const name = newProfileName.trim();
    if (!name) return;
    setProfileBusy(true);
    try {
      await saveModelMapProfile(name);
      setNewProfileName("");
      await load();
      showToast(`Saved profile "${name}"`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setProfileBusy(false);
    }
  };

  const handleSwitchProfile = async (name: string) => {
    setProfileBusy(true);
    try {
      const count = await switchModelMapProfile(name, profileReplace);
      await load();
      showToast(`Applied profile "${name}" (${count} mapping(s))`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setProfileBusy(false);
    }
  };

  const handleDeleteProfile = async (name: string) => {
    const ok = await confirm({
      title: `Delete profile "${name}"?`,
      message: `Remove saved model map profile "${name}"?`,
      confirmLabel: "Delete",
      destructive: true,
    });
    if (!ok) return;
    setProfileBusy(true);
    try {
      await deleteModelMapProfile(name);
      await load();
      showToast(`Deleted profile "${name}"`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setProfileBusy(false);
    }
  };

  const providers = matrix?.provider_order ?? [];
  const findCell = (tier: ModelTier, pid: string): MatrixCellView | undefined =>
    matrix?.cells.find((c) => c.tier === tier && c.provider_id === pid);

  return (
    <div className="space-y-4">

      {/* Header bar */}
      <div className="flex flex-wrap items-center justify-between gap-2 bg-white border rounded-lg p-3">
        <div className="flex items-center gap-3">
          <h2 className="text-base font-semibold">Routing Matrix</h2>
          <select
            className="border rounded px-2 py-1 text-sm"
            value={tool}
            onChange={(e) => setTool(e.target.value)}
          >
            {TOOLS.map((t) => (
              <option key={t} value={t}>
                {t}
              </option>
            ))}
          </select>
          <span className="text-xs text-gray-500">
            Catalog · {formatCatalogAge(matrix?.catalog_fetched_at ?? null)}
          </span>
          <button
            className="px-2 py-1 text-xs border rounded hover:bg-gray-50 disabled:opacity-50"
            disabled={refreshingCatalog}
            onClick={handleRefreshCatalog}
          >
            {refreshingCatalog ? "Refreshing…" : "Refresh"}
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            className="px-3 py-1 text-xs rounded bg-blue-600 text-white hover:bg-blue-700"
            onClick={openPresetDrawer}
          >
            Apply Preset…
          </button>
          <button
            className="px-3 py-1 text-xs rounded bg-indigo-600 text-white hover:bg-indigo-700"
            onClick={() => openSuggestDrawer()}
          >
            AI Suggest (L1)
          </button>
          <button
            className="px-3 py-1 text-xs rounded border hover:bg-gray-50 disabled:opacity-40"
            disabled={!matrix?.latest_undo_snapshot_id}
            onClick={handleUndo}
          >
            Undo
          </button>
        </div>
      </div>

      {/* Tier x Provider Matrix */}
      <div className="bg-white border rounded-lg overflow-x-auto">
        {providers.length === 0 ? (
          <div className="p-6 text-sm text-gray-500 text-center">
            No providers registered for <span className="font-mono">{tool}</span>.
          </div>
        ) : (
          <table className="min-w-full text-sm border-collapse">
            <thead>
              <tr className="bg-gray-50 border-b text-left text-xs text-gray-600">
                <th className="py-2 px-3 sticky left-0 bg-gray-50 border-r">Tier</th>
                {providers.map((pid) => (
                  <th key={pid} className="py-2 px-3 min-w-[180px] font-mono">
                    {pid}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {TIERS.map((tier) => (
                <tr key={tier} className="border-b last:border-b-0">
                  <td className="py-2.5 px-3 font-medium sticky left-0 bg-white border-r">
                    {tierDisplayLabel(tool, tier)}
                  </td>
                  {providers.map((pid) => {
                    const cell = findCell(tier, pid);
                    return (
                      <td
                        key={pid}
                        className="py-2 px-3 cursor-pointer hover:bg-blue-50/50 transition-colors"
                        onClick={() =>
                          setEditCell({
                            tier,
                            providerId: pid,
                            upstreamModel: cell?.upstream_model ?? "",
                            priority: cell?.priority != null ? String(cell.priority) : "",
                          })
                        }
                      >
                        {cell ? (
                          <div className="flex items-center gap-1.5">
                            {cell.source === "manual" && (
                              <span title="manual (protected)" className="text-xs">
                                🔒
                              </span>
                            )}
                            {cell.priority != null && (
                              <span className="text-xs px-1 rounded bg-gray-100 text-gray-700">
                                #{cell.priority}
                              </span>
                            )}
                            <span className="font-mono text-xs truncate max-w-[140px]">
                              {cell.upstream_model}
                            </span>
                            {!cell.in_catalog && (
                              <span
                                title="Not in persisted catalog"
                                className="w-2 h-2 rounded-full bg-amber-400 inline-block"
                              />
                            )}
                            {cell.circuit_open === true && (
                              <span
                                title="Circuit open"
                                className="w-2 h-2 rounded-full bg-red-500 inline-block"
                              />
                            )}
                            {cell.circuit_open === null && (
                              <span
                                title="Daemon circuit state unknown"
                                className="text-[10px] text-gray-400"
                              >
                                ?
                              </span>
                            )}
                          </div>
                        ) : (
                          <span className="text-gray-300 text-xs">—</span>
                        )}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {/* Live Explain Bar */}
      <div className="bg-white border rounded-lg p-3 space-y-2">
        <div className="flex items-center gap-2">
          <span className="text-xs font-medium text-gray-600">Explain:</span>
          <input
            className="flex-1 border rounded px-2 py-1 text-xs font-mono"
            value={explainQuery}
            onChange={(e) => setExplainQuery(e.target.value)}
            placeholder="e.g. claude-sonnet-5-5[1m]"
          />
          <button
            className="px-3 py-1 text-xs border rounded hover:bg-gray-50"
            onClick={handleExplain}
          >
            Test
          </button>
        </div>
        {explainResult && (
          <div className="text-xs text-gray-700 bg-gray-50 rounded p-2 space-y-1">
            <div>
              mode: <span className="font-semibold">{explainResult.mode}</span>
              {explainResult.resolved && (
                <>
                  {" · "}canonical:{" "}
                  <span className="font-mono">{explainResult.resolved.normalized.canonical}</span>
                  {" · "}layer:{" "}
                  <span className="font-semibold">
                    {explainResult.resolved.matched_layer.kind}
                  </span>
                </>
              )}
            </div>
            {explainResult.entries.length > 0 ? (
              <div className="font-mono">
                {explainResult.entries
                  .map((e, i) => `${i + 1}. ${e.route_id}/${e.model_override ?? "passthrough"}`)
                  .join("  →  ")}
              </div>
            ) : (
              <div className="text-amber-700">No candidates matched (passthrough)</div>
            )}
            {explainResult.excluded.length > 0 && (
              <div className="text-amber-700 font-mono">
                excluded:{" "}
                {explainResult.excluded.map((ex) => `${ex.provider_id} (${ex.reason})`).join(", ")}
              </div>
            )}
          </div>
        )}
      </div>

      {/* Bottom Collapsible Drawer: Overrides, 7d Unmatched, Legacy */}
      <div className="bg-white border rounded-lg">
        <button
          className="w-full px-3 py-2 flex items-center justify-between text-xs font-medium text-gray-700 hover:bg-gray-50"
          onClick={() => setDrawerOpen(!drawerOpen)}
        >
          <span>
            Advanced · Overrides ({overrides.length}) · Redundant (
            {matrix?.redundant_overrides.length ?? 0}) · 7d Unmatched (
            {matrix?.recent_unmatched.length ?? 0})
          </span>
          <span>{drawerOpen ? "▾" : "▸"}</span>
        </button>
        {drawerOpen && (
          <div className="p-3 border-t space-y-3 text-xs">
            <div className="flex items-center justify-between">
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={modelsMerge}
                  onChange={async (e) => {
                    const next = e.target.checked;
                    try {
                      await setModelsMerge(next);
                      setModelsMergeState(next);
                    } catch (err) {
                      showToast(String(err), "error");
                    }
                  }}
                />
                <span>models-merge (aggregated /v1/models)</span>
              </label>
            </div>

            {matrix && matrix.recent_unmatched.length > 0 && (
              <div>
                <div className="font-semibold text-gray-600 mb-1">7d Unmatched Models</div>
                <div className="flex flex-wrap gap-2">
                  {matrix.recent_unmatched.map((u) => (
                    <span
                      key={u.model}
                      className="px-2 py-0.5 rounded bg-amber-50 border border-amber-200 font-mono"
                    >
                      {u.model} ({u.count})
                    </span>
                  ))}
                </div>
              </div>
            )}

            {overrides.length > 0 && (
              <div>
                <div className="font-semibold text-gray-600 mb-1">Exact Overrides</div>
                <div className="space-y-1">
                  {overrides.map((ov) => (
                    <div
                      key={`${ov.tool}:${ov.client_model}:${ov.provider_id}`}
                      className="flex items-center justify-between bg-gray-50 px-2 py-1 rounded font-mono"
                    >
                      <span>
                        {ov.client_model} → {ov.provider_id}/{ov.upstream_model}
                      </span>
                      <button
                        className="text-red-600 hover:underline"
                        onClick={async () => {
                          try {
                            await commitRoutePlan(
                              {
                                plan_version: 1,
                                tool: ov.tool,
                                scope: { kind: "partial_upsert" },
                                origin: { kind: "manual" },
                                cell_ops: [],
                                override_ops: [
                                  {
                                    op: "remove",
                                    client_model: ov.client_model,
                                    provider_id: ov.provider_id,
                                  },
                                ],
                                rationale: [],
                              },
                              true
                            );
                            load();
                          } catch (err) {
                            showToast(String(err), "error");
                          }
                        }}
                      >
                        Remove
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}

            <div className="border-t pt-3">
              <div className="flex items-center justify-between mb-2">
                <div className="font-semibold text-gray-600">
                  Saved Model Map Profiles ({profiles.length})
                </div>
                <label className="flex items-center gap-1.5 text-gray-500">
                  <input
                    type="checkbox"
                    checked={profileReplace}
                    onChange={(e) => setProfileReplace(e.target.checked)}
                  />
                  <span>Replace existing mappings on switch</span>
                </label>
              </div>
              <div className="flex items-center gap-2 mb-2">
                <input
                  type="text"
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  placeholder="New profile name…"
                  className="border rounded px-2 py-1 text-xs flex-1"
                />
                <button
                  type="button"
                  disabled={profileBusy || !newProfileName.trim()}
                  onClick={handleSaveProfile}
                  className="px-2.5 py-1 rounded bg-gray-900 text-white disabled:opacity-40"
                >
                  Save current
                </button>
              </div>
              {profiles.length > 0 && (
                <div className="space-y-1">
                  {profiles.map((prof) => (
                    <div
                      key={prof.name}
                      className="flex items-center justify-between bg-gray-50 px-2 py-1 rounded"
                    >
                      <div className="flex items-center gap-2">
                        <span className="font-mono font-medium">{prof.name}</span>
                        <span className="text-gray-400">({prof.rule_count} rules)</span>
                        {prof.is_active && (
                          <span className="px-1.5 py-0.2 rounded bg-emerald-100 text-emerald-700">
                            active
                          </span>
                        )}
                      </div>
                      <div className="flex items-center gap-2">
                        <button
                          type="button"
                          disabled={profileBusy}
                          onClick={() => handleSwitchProfile(prof.name)}
                          className="text-blue-600 hover:underline disabled:opacity-40"
                        >
                          Switch
                        </button>
                        <button
                          type="button"
                          disabled={profileBusy}
                          onClick={() => handleDeleteProfile(prof.name)}
                          className="text-red-600 hover:underline disabled:opacity-40"
                        >
                          Delete
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            {legacyMappings.length > 0 && (
              <div>
                <div className="font-semibold text-gray-600 mb-1">
                  Legacy model_mappings ({legacyMappings.length})
                </div>
                <div className="space-y-1">
                  {legacyMappings.map((m) => (
                    <div
                      key={`${m.alias}:${m.provider_id}`}
                      className="flex items-center justify-between bg-gray-50 px-2 py-1 rounded font-mono"
                    >
                      <span>
                        {m.alias} → {m.provider_id}={m.upstream_model}
                      </span>
                      <button
                        className="text-red-600 hover:underline"
                        onClick={async () => {
                          try {
                            await removeModelMapping(m.alias, m.provider_id);
                            load();
                          } catch (err) {
                            showToast(String(err), "error");
                          }
                        }}
                      >
                        Delete
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}
      </div>

      {/* Cell Edit Modal */}
      {editCell && (
        <div className="fixed inset-0 z-40 bg-black/30 flex items-center justify-center p-4">
          <div className="bg-white rounded-lg shadow-xl w-[420px] max-w-full p-4 space-y-3">
            <h3 className="text-sm font-semibold">
              Edit Cell · {tierDisplayLabel(tool, editCell.tier)} / {editCell.providerId}
            </h3>
            <div>
              <label className="block text-xs text-gray-500 mb-1">Upstream Model</label>
              <input
                className="w-full border rounded px-2 py-1.5 text-sm font-mono"
                value={editCell.upstreamModel}
                onChange={(e) =>
                  setEditCell({ ...editCell, upstreamModel: e.target.value })
                }
              />
            </div>
            <div>
              <label className="block text-xs text-gray-500 mb-1">
                Priority Override (optional, ascending)
              </label>
              <input
                className="w-full border rounded px-2 py-1.5 text-sm font-mono"
                value={editCell.priority}
                onChange={(e) => setEditCell({ ...editCell, priority: e.target.value })}
                placeholder="blank = inherit tool_routes order"
              />
            </div>
            <div className="flex justify-between pt-2">
              <button
                className="px-3 py-1.5 text-xs text-red-600 border border-red-200 rounded hover:bg-red-50"
                onClick={removeCell}
              >
                Clear Cell
              </button>
              <div className="flex gap-2">
                <button
                  className="px-3 py-1.5 text-xs border rounded"
                  onClick={() => setEditCell(null)}
                >
                  Cancel
                </button>
                <button
                  className="px-3 py-1.5 text-xs rounded bg-blue-600 text-white hover:bg-blue-700"
                  onClick={saveCell}
                >
                  Save (Manual)
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Plan Preview / Commit Drawer */}
      {planDrawerOpen && (
        <div className="fixed inset-0 z-40 bg-black/30 flex justify-end">
          <div className="bg-white w-[480px] max-w-full h-full shadow-2xl p-5 flex flex-col">
            <div className="flex items-center justify-between mb-3">
              <h3 className="text-base font-semibold">
                {planMode === "preset" ? "Apply Preset Plan" : "L1 Route Suggest"}
              </h3>
              <button
                className="text-sm text-gray-500 hover:text-gray-800"
                onClick={() => setPlanDrawerOpen(false)}
              >
                ✕
              </button>
            </div>

            {planMode === "preset" ? (
              <div className="space-y-2 mb-3">
                <div className="grid grid-cols-2 gap-2">
                  <select
                    className="border rounded px-2 py-1.5 text-xs"
                    value={presetId}
                    onChange={(e) => {
                      const next = e.target.value;
                      setPresetId(next);
                      void updatePresetPreview(
                        next,
                        presetProvider,
                        presetReplace,
                        presetReplaceAll,
                        forceManual
                      );
                    }}
                  >
                    {templates.map((t) => (
                      <option key={t.id} value={t.id}>
                        {t.name}
                      </option>
                    ))}
                  </select>
                  <select
                    className="border rounded px-2 py-1.5 text-xs font-mono"
                    value={presetProvider}
                    onChange={(e) => {
                      const next = e.target.value;
                      setPresetProvider(next);
                      void updatePresetPreview(
                        presetId,
                        next,
                        presetReplace,
                        presetReplaceAll,
                        forceManual
                      );
                    }}
                  >
                    <option value="*">* (all providers)</option>
                    {providers.map((p) => (
                      <option key={p} value={p}>
                        {p}
                      </option>
                    ))}
                  </select>
                </div>
                <div className="flex items-center gap-4 text-xs text-gray-600">
                  <label className="flex items-center gap-1 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={presetReplace}
                      onChange={(e) => {
                        const checked = e.target.checked;
                        setPresetReplace(checked);
                        if (checked) setPresetReplaceAll(false);
                        void updatePresetPreview(
                          presetId,
                          presetProvider,
                          checked,
                          false,
                          forceManual
                        );
                      }}
                    />
                    Replace matching tiers
                  </label>
                  <label className="flex items-center gap-1 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={presetReplaceAll}
                      onChange={(e) => {
                        const checked = e.target.checked;
                        setPresetReplaceAll(checked);
                        if (checked) setPresetReplace(false);
                        void updatePresetPreview(
                          presetId,
                          presetProvider,
                          false,
                          checked,
                          forceManual
                        );
                      }}
                    />
                    Replace all tool routes
                  </label>
                </div>
              </div>
            ) : (
              <div className="mb-3">
                <select
                  className="w-full border rounded px-2 py-1.5 text-xs"
                  value={strategy}
                  onChange={(e) => {
                    const next = e.target.value as SuggestStrategy;
                    setStrategy(next);
                    openSuggestDrawer(next);
                  }}
                >
                  <option value="cost_first">Cost First</option>
                  <option value="quality_first">Quality First</option>
                  <option value="local_fast_cloud_flagship">Local Fast + Cloud Flagship</option>
                </select>
              </div>
            )}

            {planPreview?.impact && (
              <div className="bg-blue-50 border border-blue-200 rounded p-2.5 text-xs mb-3">
                Replay ({planPreview.impact.window_days}d):{" "}
                {planPreview.impact.replayed_requests} reqs · unmatched{" "}
                {planPreview.impact.unmatched_before} → {planPreview.impact.unmatched_after} · est
                ${planPreview.impact.estimated_cost_usd_before.toFixed(2)} → $
                {planPreview.impact.estimated_cost_usd_after.toFixed(2)}
              </div>
            )}

            <div className="flex-1 overflow-y-auto space-y-1.5 text-xs">
              {planPreview?.cell_diffs.map((d, idx) => {
                const diff = formatCellDiffAction(d.action);
                const toneCls =
                  diff.tone === "green"
                    ? "bg-emerald-100 text-emerald-700"
                    : diff.tone === "blue"
                      ? "bg-blue-100 text-blue-700"
                      : diff.tone === "red"
                        ? "bg-red-100 text-red-700"
                        : diff.tone === "amber"
                          ? "bg-amber-100 text-amber-800"
                          : "bg-gray-100 text-gray-600";
                return (
                  <div key={idx} className="border rounded p-2 space-y-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono font-semibold">
                        {d.tier}/{d.provider_id}
                      </span>
                      <span className={`px-1.5 py-0.5 rounded text-[10px] font-medium ${toneCls}`}>
                        {diff.label}
                      </span>
                    </div>
                    <div className="font-mono text-gray-600 break-all">{diff.detail}</div>
                  </div>
                );
              })}
              {planPreview?.issues.map((iss, idx) => (
                <div
                  key={`iss-${idx}`}
                  className={`rounded p-2 ${
                    iss.severity === "error"
                      ? "bg-red-50 text-red-700"
                      : "bg-amber-50 text-amber-800"
                  }`}
                >
                  [{iss.code}] {iss.message}
                </div>
              ))}
            </div>

            <div className="pt-3 border-t mt-3 flex items-center justify-between">
              <label className="flex items-center gap-1.5 text-xs">
                <input
                  type="checkbox"
                  checked={forceManual}
                  onChange={async (e) => {
                    const next = e.target.checked;
                    setForceManual(next);
                    if (activePlan) {
                      try {
                        setPlanPreview(await previewRoutePlan(activePlan, next));
                      } catch (err) {
                        showToast(String(err), "error");
                      }
                    }
                  }}
                />
                <span>Force overwrite manual</span>
              </label>
              <button
                className="px-4 py-1.5 text-xs rounded bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
                disabled={committing || !planPreview?.can_commit}
                onClick={handleCommitPlan}
              >
                {committing ? "Committing…" : "Commit Plan"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
