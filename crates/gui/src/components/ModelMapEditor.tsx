import { useCallback, useEffect, useRef, useState } from "react";
import type {
  MatrixCellView,
  ModelMapProfileDto,
  ModelMapTemplateDto,
  ModelMappingDto,
  ModelOverrideRow,
  ModelTier,
  PlanPreview,
  RoutePlan,
  RoutingMatrixView,
  SuggestStrategy,
} from "../types";
import {
  buildPresetPlan,
  commitRoutePlan,
  deleteModelMapProfile,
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
import { buildUnmatchedFixPlan, inferUnmatchedTierHint } from "../modelMapHelpers";
import { createRequestGate, formatCellDiffAction } from "../requestGuard";
import { useConfirm } from "./ConfirmDialog";
import ExplainRouteBar from "./ExplainRouteBar";
import ModelCombobox from "./ModelCombobox";
import { useToast } from "./Toast";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  LockIcon,
  RefreshIcon,
  SparklesIcon,
  UndoIcon,
  XIcon,
} from "./Icons";
import { Badge, StatusDot, Switch } from "./ui";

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
  if (!ts) return "never synced";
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

  const [editCell, setEditCell] = useState<{
    tier: ModelTier;
    providerId: string;
    upstreamModel: string;
    priority: string;
  } | null>(null);
  const [savingCell, setSavingCell] = useState(false);

  const [fixUnmatched, setFixUnmatched] = useState<{
    clientModel: string;
    count: number;
    providerId: string;
    upstreamModel: string;
    asOverride: boolean;
    tier: ModelTier;
  } | null>(null);
  const [fixingUnmatched, setFixingUnmatched] = useState(false);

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

  const [explainVersion, setExplainVersion] = useState(0);
  const [catalogVersion, setCatalogVersion] = useState(0);
  const bumpExplain = useCallback(() => setExplainVersion((v) => v + 1), []);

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

  useEffect(() => {
    if (!fixUnmatched && !editCell) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if (fixUnmatched && !fixingUnmatched) {
        setFixUnmatched(null);
      } else if (editCell && !savingCell) {
        setEditCell(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [fixUnmatched, fixingUnmatched, editCell, savingCell]);

  const handleRefreshCatalog = async () => {
    setRefreshingCatalog(true);
    try {
      const report = await refreshProviderCatalog();
      await load();
      setCatalogVersion((v) => v + 1);
      bumpExplain();
      const failed = report.providers.filter((p) => p.error);
      if (failed.length > 0) {
        showToast(
          `Refreshed ${report.total_models} models; ${failed.length} provider(s) failed`,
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

  const handleUndo = async () => {
    try {
      const res = await undoRouteChange(tool);
      await load();
      bumpExplain();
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
      bumpExplain();
      showToast(
        `Applied ${receipt.applied_cells} cell(s) (skipped ${receipt.skipped_manual_cells} manual)`,
        "success"
      );
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setCommitting(false);
    }
  };

  const saveCell = async () => {
    if (!editCell || savingCell || !editCell.upstreamModel.trim()) return;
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
    setSavingCell(true);
    try {
      await commitRoutePlan(plan, true);
      setEditCell(null);
      await load();
      bumpExplain();
      showToast("Cell updated (manual lock)", "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSavingCell(false);
    }
  };

  const removeCell = async () => {
    if (!editCell || savingCell) return;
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
    setSavingCell(true);
    try {
      await commitRoutePlan(plan, true);
      setEditCell(null);
      await load();
      bumpExplain();
      showToast("Cell cleared", "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSavingCell(false);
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
      bumpExplain();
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

  const openUnmatchedFix = (clientModel: string, count: number) => {
    const inferred = inferUnmatchedTierHint(clientModel, tool);
    setFixUnmatched({
      clientModel,
      count,
      providerId: providers[0] ?? "",
      upstreamModel: "",
      asOverride: inferred === null,
      tier: inferred ?? "balanced",
    });
  };

  const conflictingManualCell =
    fixUnmatched && !fixUnmatched.asOverride && fixUnmatched.providerId
      ? (() => {
          const existing = findCell(fixUnmatched.tier, fixUnmatched.providerId);
          return existing && existing.source === "manual" ? existing : null;
        })()
      : null;

  const commitUnmatchedFix = async () => {
    if (
      !fixUnmatched ||
      fixingUnmatched ||
      !fixUnmatched.providerId ||
      !fixUnmatched.upstreamModel.trim()
    ) {
      return;
    }
    const existingManual = !fixUnmatched.asOverride
      ? findCell(fixUnmatched.tier, fixUnmatched.providerId)
      : undefined;
    const overwriteManual = existingManual?.source === "manual";
    if (overwriteManual && existingManual) {
      const ok = await confirm({
        title: "Overwrite manual cell?",
        message: `${tierDisplayLabel(tool, fixUnmatched.tier)} × ${fixUnmatched.providerId} already has a locked manual mapping (${existingManual.upstream_model}). Replace it with ${fixUnmatched.upstreamModel.trim()}?`,
        confirmLabel: "Overwrite",
        destructive: true,
      });
      if (!ok) return;
    }
    setFixingUnmatched(true);
    try {
      const plan = buildUnmatchedFixPlan({
        tool,
        clientModel: fixUnmatched.clientModel,
        providerId: fixUnmatched.providerId,
        upstreamModel: fixUnmatched.upstreamModel,
        asOverride: fixUnmatched.asOverride,
        tier: fixUnmatched.asOverride ? null : fixUnmatched.tier,
      });
      await commitRoutePlan(plan, overwriteManual);
      const mapped = `${fixUnmatched.clientModel} -> ${fixUnmatched.providerId}/${fixUnmatched.upstreamModel.trim()}`;
      setFixUnmatched(null);
      await load();
      bumpExplain();
      showToast(`Mapped ${mapped}`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setFixingUnmatched(false);
    }
  };

  const totalUnmatchedCount =
    matrix?.recent_unmatched.reduce((acc, u) => acc + u.count, 0) ?? 0;

  return (
    <div className="space-y-4">
      {/* Header bar */}
      <div className="console-panel p-4 flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-3">
          <h2 className="text-[14px] font-semibold text-[var(--ink-primary)]">
            Routing matrix
          </h2>
          <select
            className="console-input font-mono text-xs py-1"
            value={tool}
            onChange={(e) => setTool(e.target.value)}
          >
            {TOOLS.map((t) => (
              <option key={t} value={t}>
                {t}
              </option>
            ))}
          </select>
          <span className="text-xs text-[var(--ink-muted)]">
            Catalog: {formatCatalogAge(matrix?.catalog_fetched_at ?? null)}
          </span>
          <button
            type="button"
            className="btn-secondary py-1 px-2.5 text-xs"
            disabled={refreshingCatalog}
            onClick={handleRefreshCatalog}
          >
            <RefreshIcon size={12} className={refreshingCatalog ? "animate-spin" : ""} />
            <span>{refreshingCatalog ? "Syncing…" : "Refresh catalog"}</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            className="btn-primary py-1.5 px-3 text-xs"
            onClick={openPresetDrawer}
          >
            Apply preset
          </button>
          <button
            type="button"
            className="btn-secondary py-1.5 px-3 text-xs"
            onClick={() => openSuggestDrawer()}
          >
            <SparklesIcon size={12} />
            <span>Auto suggest</span>
          </button>
          <button
            type="button"
            className="btn-secondary py-1.5 px-2.5 text-xs"
            disabled={!matrix?.latest_undo_snapshot_id}
            onClick={handleUndo}
          >
            <UndoIcon size={12} />
            <span>Undo</span>
          </button>
        </div>
      </div>

      {/* Compact unmatched alert banner */}
      {matrix && matrix.recent_unmatched.length > 0 && (
        <div className="rounded-lg border border-amber-500/35 bg-[var(--warning-soft)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-2 text-xs text-amber-800 dark:text-amber-200">
          <span>
            <strong>{totalUnmatchedCount}</strong> unmatched request(s) across{" "}
            <strong>{matrix.recent_unmatched.length}</strong> model(s) in the last 7 days.
          </span>
          <button
            type="button"
            className="btn-secondary py-1 px-2.5 text-xs"
            onClick={() => {
              const first = matrix.recent_unmatched[0];
              if (first) openUnmatchedFix(first.model, first.count);
            }}
          >
            Fix unmatched
          </button>
        </div>
      )}

      {/* Tier x Provider Matrix */}
      <div className="console-panel overflow-x-auto">
        {providers.length === 0 ? (
          <div className="p-8 text-xs text-[var(--ink-muted)] text-center">
            No providers registered for <span className="font-mono">{tool}</span>.
          </div>
        ) : (
          <table className="min-w-full text-[13px] border-collapse">
            <thead>
              <tr className="bg-[var(--bg-subtle)]/80 border-b border-[var(--border)] text-left text-xs font-medium text-[var(--ink-secondary)]">
                <th className="py-2.5 px-4 sticky left-0 bg-[var(--bg-subtle)] border-r border-[var(--border)] w-28">
                  Tier
                </th>
                {providers.map((pid) => (
                  <th key={pid} className="py-2.5 px-4 min-w-[230px] font-mono">
                    {pid}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--border)]">
              {TIERS.map((tier) => (
                <tr key={tier}>
                  <td className="py-3 px-4 font-medium text-[var(--ink-primary)] sticky left-0 bg-[var(--bg-surface)] border-r border-[var(--border)]">
                    {tierDisplayLabel(tool, tier)}
                  </td>
                  {providers.map((pid) => {
                    const cell = findCell(tier, pid);
                    return (
                      <td
                        key={pid}
                        className="py-2.5 px-4 cursor-pointer hover:bg-[var(--accent-soft)]/50 transition-colors"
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
                              <span
                                title="Manual cell (protected from presets)"
                                className="text-[var(--ink-secondary)] shrink-0"
                              >
                                <LockIcon size={12} />
                              </span>
                            )}
                            {cell.priority != null && (
                              <Badge mono tone="neutral">
                                #{cell.priority}
                              </Badge>
                            )}
                            <span
                              className="font-mono text-xs text-[var(--ink-primary)] truncate max-w-[215px]"
                              title={cell.upstream_model}
                            >
                              {cell.upstream_model}
                            </span>
                            {!cell.in_catalog && (
                              <span title="Not found in persisted catalog">
                                <StatusDot tone="amber" />
                              </span>
                            )}
                            {cell.circuit_open === true && (
                              <span title="Circuit open">
                                <StatusDot tone="red" />
                              </span>
                            )}
                          </div>
                        ) : (
                          <span className="text-[var(--ink-muted)]/45 text-xs">—</span>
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
      <ExplainRouteBar tool={tool} refreshKey={explainVersion} />

      {/* Advanced Collapsible Drawer */}
      <div className="console-panel overflow-hidden">
        <button
          type="button"
          className="w-full px-4 py-3 flex items-center justify-between text-xs font-medium text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]/60 transition-colors"
          onClick={() => setDrawerOpen(!drawerOpen)}
        >
          <span className="flex items-center gap-2">
            {drawerOpen ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
            <span>Advanced</span>
            <Badge mono tone="neutral">
              {overrides.length} overrides
            </Badge>
            {(matrix?.recent_unmatched.length ?? 0) > 0 && (
              <Badge mono tone="amber">
                {matrix?.recent_unmatched.length} unmatched (7d)
              </Badge>
            )}
          </span>
          <span className="text-[var(--ink-muted)]">{drawerOpen ? "Hide" : "Show"}</span>
        </button>

        {drawerOpen && (
          <div className="p-4 border-t border-[var(--border)] space-y-4 text-xs">
            <div className="console-well p-3 flex items-center justify-between gap-3">
              <div>
                <div className="font-medium text-[var(--ink-primary)]">
                  Models merge (/v1/models)
                </div>
                <div className="text-[var(--ink-muted)] mt-0.5">
                  Aggregate model catalogs across all configured routes instead of returning the primary route only.
                </div>
              </div>
              <Switch
                checked={modelsMerge}
                ariaLabel="Models merge"
                onChange={async (next) => {
                  try {
                    await setModelsMerge(next);
                    setModelsMergeState(next);
                    bumpExplain();
                    showToast(`Models merge: ${next ? "On" : "Off"}`, "success");
                  } catch (err) {
                    showToast(String(err), "error");
                  }
                }}
              />
            </div>

            {matrix && matrix.recent_unmatched.length > 0 && (
              <div>
                <div className="font-medium text-[var(--ink-secondary)] mb-1.5">
                  Unmatched models (last 7 days — click to bind)
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {matrix.recent_unmatched.map((u) => (
                    <button
                      key={u.model}
                      type="button"
                      className="inline-flex items-center rounded-md hover:opacity-85 transition-opacity focus:outline-none focus:ring-2 focus:ring-amber-500/50"
                      onClick={() => openUnmatchedFix(u.model, u.count)}
                      title="Click to map this unmatched model"
                    >
                      <Badge mono tone="amber">
                        {u.model} ({u.count}) · Fix
                      </Badge>
                    </button>
                  ))}
                </div>
              </div>
            )}

            {overrides.length > 0 && (
              <div>
                <div className="font-medium text-[var(--ink-secondary)] mb-1.5">
                  Exact model overrides
                </div>
                <div className="space-y-1">
                  {overrides.map((ov) => (
                    <div
                      key={`${ov.tool}:${ov.client_model}:${ov.provider_id}`}
                      className="flex items-center justify-between console-well px-3 py-1.5 font-mono"
                    >
                      <span className="text-[var(--ink-primary)]">
                        {ov.client_model} = {ov.provider_id}/{ov.upstream_model}
                      </span>
                      <button
                        type="button"
                        className="text-[var(--danger)] hover:underline font-sans"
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
                            await load();
                            bumpExplain();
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

            <div className="border-t border-[var(--border)] pt-3 space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="font-medium text-[var(--ink-secondary)]">
                  Saved model map profiles ({profiles.length})
                </div>
                <label className="flex items-center gap-2 text-[var(--ink-muted)]">
                  <Switch
                    checked={profileReplace}
                    ariaLabel="Replace existing mappings on switch"
                    onChange={setProfileReplace}
                  />
                  <span>Replace existing mappings on switch</span>
                </label>
              </div>
              <div className="flex items-center gap-2">
                <input
                  type="text"
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  placeholder="Profile name…"
                  className="console-input flex-1 text-xs"
                />
                <button
                  type="button"
                  disabled={profileBusy || !newProfileName.trim()}
                  onClick={handleSaveProfile}
                  className="btn-primary py-1.5 px-3 text-xs"
                >
                  Save current
                </button>
              </div>
              {profiles.length > 0 && (
                <div className="space-y-1">
                  {profiles.map((prof) => (
                    <div
                      key={prof.name}
                      className="flex items-center justify-between console-well px-3 py-2"
                    >
                      <div className="flex items-center gap-2">
                        <span className="font-mono font-medium text-[var(--ink-primary)]">
                          {prof.name}
                        </span>
                        <span className="text-[var(--ink-muted)]">
                          {prof.rule_count} rules
                        </span>
                        {prof.is_active && <Badge tone="green">Active</Badge>}
                      </div>
                      <div className="flex items-center gap-3">
                        <button
                          type="button"
                          disabled={profileBusy}
                          onClick={() => handleSwitchProfile(prof.name)}
                          className="text-[var(--accent-ink)] font-medium hover:underline disabled:opacity-40"
                        >
                          Switch
                        </button>
                        <button
                          type="button"
                          disabled={profileBusy}
                          onClick={() => handleDeleteProfile(prof.name)}
                          className="text-[var(--danger)] hover:underline disabled:opacity-40"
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
              <div className="border-t border-[var(--border)] pt-3">
                <div className="font-medium text-[var(--ink-secondary)] mb-1.5">
                  Legacy model mappings ({legacyMappings.length})
                </div>
                <div className="space-y-1">
                  {legacyMappings.map((m) => (
                    <div
                      key={`${m.alias}:${m.provider_id}`}
                      className="flex items-center justify-between console-well px-3 py-1.5 font-mono"
                    >
                      <span className="text-[var(--ink-primary)]">
                        {m.alias} = {m.provider_id}/{m.upstream_model}
                      </span>
                      <button
                        type="button"
                        className="text-[var(--danger)] hover:underline font-sans"
                        onClick={async () => {
                          try {
                            await removeModelMapping(m.alias, m.provider_id);
                            await load();
                            bumpExplain();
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

      {/* Unmatched Quick-Fix Modal */}
      {fixUnmatched && (
        <div
          className="fixed inset-0 z-40 bg-black/45 backdrop-blur-sm flex items-center justify-center p-4"
          onClick={() => {
            if (!fixingUnmatched) setFixUnmatched(null);
          }}
        >
          <div
            className="console-panel shadow-2xl w-[460px] max-w-full"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="px-5 py-3.5 border-b border-[var(--border)] flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold text-[var(--ink-primary)]">
                  Fix unmatched model
                </h3>
                <p className="text-xs text-[var(--ink-muted)] font-mono mt-0.5">
                  {fixUnmatched.clientModel} ({fixUnmatched.count}× in 7d)
                </p>
              </div>
              <button
                type="button"
                aria-label="Close"
                disabled={fixingUnmatched}
                className="p-1 rounded text-[var(--ink-muted)] hover:text-[var(--ink-primary)] disabled:opacity-40"
                onClick={() => setFixUnmatched(null)}
              >
                <XIcon size={14} />
              </button>
            </div>
            <div className="p-5 space-y-3.5 text-xs">
              {matrix && matrix.recent_unmatched.length > 1 && (
                <div>
                  <label className="block font-medium text-[var(--ink-secondary)] mb-1">
                    Unmatched model ({matrix.recent_unmatched.length})
                  </label>
                  <select
                    className="console-input w-full font-mono text-xs"
                    value={fixUnmatched.clientModel}
                    onChange={(e) => {
                      const picked = matrix.recent_unmatched.find(
                        (u) => u.model === e.target.value
                      );
                      if (!picked) return;
                      const inferred = inferUnmatchedTierHint(picked.model, tool);
                      setFixUnmatched({
                        ...fixUnmatched,
                        clientModel: picked.model,
                        count: picked.count,
                        asOverride: inferred === null,
                        tier: inferred ?? fixUnmatched.tier,
                      });
                    }}
                  >
                    {matrix.recent_unmatched.map((u) => (
                      <option key={u.model} value={u.model}>
                        {u.model} ({u.count}×)
                      </option>
                    ))}
                  </select>
                </div>
              )}

              <div className="flex gap-2">
                <button
                  type="button"
                  className={
                    fixUnmatched.asOverride
                      ? "btn-primary flex-1 py-1.5 text-xs"
                      : "btn-secondary flex-1 py-1.5 text-xs"
                  }
                  onClick={() =>
                    setFixUnmatched({ ...fixUnmatched, asOverride: true })
                  }
                >
                  Exact override
                </button>
                <button
                  type="button"
                  className={
                    !fixUnmatched.asOverride
                      ? "btn-primary flex-1 py-1.5 text-xs"
                      : "btn-secondary flex-1 py-1.5 text-xs"
                  }
                  onClick={() =>
                    setFixUnmatched({ ...fixUnmatched, asOverride: false })
                  }
                >
                  Tier cell
                </button>
              </div>

              {!fixUnmatched.asOverride && (
                <div>
                  <label className="block font-medium text-[var(--ink-secondary)] mb-1">
                    Target tier
                  </label>
                  <select
                    className="console-input w-full font-mono text-xs"
                    value={fixUnmatched.tier}
                    onChange={(e) =>
                      setFixUnmatched({
                        ...fixUnmatched,
                        tier: e.target.value as ModelTier,
                      })
                    }
                  >
                    {TIERS.map((t) => (
                      <option key={t} value={t}>
                        {tierDisplayLabel(tool, t)} ({t})
                      </option>
                    ))}
                  </select>
                </div>
              )}

              <div>
                <label className="block font-medium text-[var(--ink-secondary)] mb-1">
                  Provider
                </label>
                {providers.length === 0 ? (
                  <div className="rounded-lg border border-amber-500/35 bg-[var(--warning-soft)] px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                    No providers registered for <span className="font-mono">{tool}</span>. Add a provider first before applying a quick-fix.
                  </div>
                ) : (
                  <select
                    className="console-input w-full font-mono text-xs"
                    value={fixUnmatched.providerId}
                    onChange={(e) =>
                      setFixUnmatched({
                        ...fixUnmatched,
                        providerId: e.target.value,
                        upstreamModel: "",
                      })
                    }
                  >
                    {providers.map((pid) => (
                      <option key={pid} value={pid}>
                        {pid}
                      </option>
                    ))}
                  </select>
                )}
              </div>

              {conflictingManualCell && (
                <div className="rounded-lg border border-amber-500/35 bg-[var(--warning-soft)] px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                  Existing manual cell (<span className="font-mono">{conflictingManualCell.upstream_model}</span>) will be overwritten after confirmation.
                </div>
              )}

              <div>
                <label className="block font-medium text-[var(--ink-secondary)] mb-1">
                  Upstream model
                </label>
                <ModelCombobox
                  providerId={fixUnmatched.providerId || undefined}
                  tool={tool}
                  refreshKey={catalogVersion}
                  disabled={providers.length === 0}
                  value={fixUnmatched.upstreamModel}
                  ariaLabel="Upstream model for unmatched fix"
                  autoFocus
                  onChange={(upstreamModel) =>
                    setFixUnmatched({ ...fixUnmatched, upstreamModel })
                  }
                  onEnterSelect={commitUnmatchedFix}
                />
              </div>
            </div>
            <div className="px-5 py-3 border-t border-[var(--border)] bg-[var(--bg-subtle)]/40 flex justify-end gap-2">
              <button
                type="button"
                className="btn-secondary text-xs py-1.5"
                disabled={fixingUnmatched}
                onClick={() => setFixUnmatched(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn-primary text-xs py-1.5"
                disabled={
                  fixingUnmatched ||
                  !fixUnmatched.providerId ||
                  !fixUnmatched.upstreamModel.trim()
                }
                onClick={commitUnmatchedFix}
              >
                {fixingUnmatched ? "Saving…" : "Apply fix"}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Cell Edit Modal */}
      {editCell && (
        <div
          className="fixed inset-0 z-40 bg-black/45 backdrop-blur-sm flex items-center justify-center p-4"
          onClick={() => {
            if (!savingCell) setEditCell(null);
          }}
        >
          <div
            className="console-panel shadow-2xl w-[440px] max-w-full"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="px-5 py-3.5 border-b border-[var(--border)] flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold text-[var(--ink-primary)]">
                  Edit routing cell
                </h3>
                <p className="text-xs text-[var(--ink-muted)] font-mono mt-0.5">
                  {tierDisplayLabel(tool, editCell.tier)} / {editCell.providerId}
                </p>
              </div>
              <button
                type="button"
                aria-label="Close"
                disabled={savingCell}
                className="p-1 rounded text-[var(--ink-muted)] hover:text-[var(--ink-primary)] disabled:opacity-40"
                onClick={() => setEditCell(null)}
              >
                <XIcon size={14} />
              </button>
            </div>
            <div className="p-5 space-y-3.5">
              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Upstream model
                </label>
                <ModelCombobox
                  providerId={editCell.providerId}
                  tool={tool}
                  refreshKey={catalogVersion}
                  value={editCell.upstreamModel}
                  ariaLabel="Upstream model"
                  autoFocus
                  onChange={(upstreamModel) =>
                    setEditCell({ ...editCell, upstreamModel })
                  }
                  onEnterSelect={saveCell}
                />
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Priority override (optional, ascending)
                </label>
                <input
                  className="console-input w-full font-mono"
                  value={editCell.priority}
                  onChange={(e) =>
                    setEditCell({ ...editCell, priority: e.target.value })
                  }
                  placeholder="Blank inherits tool route order"
                />
              </div>
            </div>
            <div className="px-5 py-3 border-t border-[var(--border)] bg-[var(--bg-subtle)]/40 flex justify-between">
              <button
                type="button"
                className="btn-secondary text-[var(--danger)] text-xs py-1.5"
                disabled={savingCell}
                onClick={removeCell}
              >
                Clear cell
              </button>
              <div className="flex gap-2">
                <button
                  type="button"
                  className="btn-secondary text-xs py-1.5"
                  disabled={savingCell}
                  onClick={() => setEditCell(null)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="btn-primary text-xs py-1.5"
                  disabled={savingCell || !editCell.upstreamModel.trim()}
                  onClick={saveCell}
                >
                  {savingCell ? "Saving…" : "Save manual cell"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Plan Preview / Commit Drawer */}
      {planDrawerOpen && (
        <div
          className="fixed inset-0 z-40 bg-black/45 backdrop-blur-sm flex justify-end"
          onClick={() => setPlanDrawerOpen(false)}
        >
          <div
            className="bg-[var(--bg-surface)] border-l border-[var(--border)] w-[500px] max-w-full h-full shadow-2xl flex flex-col"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="px-5 py-4 border-b border-[var(--border)] flex items-center justify-between">
              <h3 className="text-[15px] font-semibold text-[var(--ink-primary)]">
                {planMode === "preset" ? "Apply preset plan" : "Auto-suggested route plan"}
              </h3>
              <button
                type="button"
                aria-label="Close"
                className="p-1 rounded text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
                onClick={() => setPlanDrawerOpen(false)}
              >
                <XIcon size={15} />
              </button>
            </div>

            <div className="p-5 flex-1 overflow-y-auto space-y-4">
              {planMode === "preset" ? (
                <div className="space-y-3">
                  <div className="grid grid-cols-2 gap-2.5">
                    <select
                      className="console-input text-xs"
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
                      className="console-input text-xs font-mono"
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
                  <div className="flex flex-wrap items-center gap-4 text-xs text-[var(--ink-secondary)]">
                    <label className="flex items-center gap-2 cursor-pointer">
                      <Switch
                        checked={presetReplace}
                        ariaLabel="Replace matching tiers"
                        onChange={(checked) => {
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
                      <span>Replace matching tiers</span>
                    </label>
                    <label className="flex items-center gap-2 cursor-pointer">
                      <Switch
                        checked={presetReplaceAll}
                        ariaLabel="Replace all tool routes"
                        onChange={(checked) => {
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
                      <span>Replace all tool routes</span>
                    </label>
                  </div>
                </div>
              ) : (
                <select
                  className="console-input w-full text-xs"
                  value={strategy}
                  onChange={(e) => {
                    const next = e.target.value as SuggestStrategy;
                    setStrategy(next);
                    openSuggestDrawer(next);
                  }}
                >
                  <option value="cost_first">Cost first</option>
                  <option value="quality_first">Quality first</option>
                  <option value="local_fast_cloud_flagship">
                    Local fast + cloud flagship
                  </option>
                </select>
              )}

              {planPreview?.impact && (
                <div className="rounded-lg bg-[var(--accent-soft)] border border-[var(--accent)]/25 px-3.5 py-2.5 text-xs text-[var(--accent-ink)] tabular-nums">
                  Replay ({planPreview.impact.window_days}d):{" "}
                  <strong>{planPreview.impact.replayed_requests}</strong> reqs, unmatched{" "}
                  {planPreview.impact.unmatched_before} to{" "}
                  {planPreview.impact.unmatched_after}, est. $
                  {planPreview.impact.estimated_cost_usd_before.toFixed(2)} to $
                  {planPreview.impact.estimated_cost_usd_after.toFixed(2)}
                </div>
              )}

              <div className="space-y-2 text-xs">
                {planPreview?.cell_diffs.map((d, idx) => {
                  const diff = formatCellDiffAction(d.action);
                  const tone =
                    diff.tone === "green"
                      ? "green"
                      : diff.tone === "blue"
                        ? "accent"
                        : diff.tone === "red"
                          ? "red"
                          : diff.tone === "amber"
                            ? "amber"
                            : "neutral";
                  return (
                    <div key={idx} className="console-well p-2.5 space-y-1">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-mono font-semibold text-[var(--ink-primary)]">
                          {d.tier}/{d.provider_id}
                        </span>
                        <Badge tone={tone}>{diff.label}</Badge>
                      </div>
                      <div className="font-mono text-[var(--ink-secondary)] break-all">
                        {diff.detail}
                      </div>
                    </div>
                  );
                })}
                {planPreview?.issues.map((iss, idx) => (
                  <div
                    key={`iss-${idx}`}
                    className={`rounded-lg px-3 py-2 border ${
                      iss.severity === "error"
                        ? "bg-[var(--danger-soft)] text-red-700 dark:text-red-300 border-red-500/30"
                        : "bg-[var(--warning-soft)] text-amber-800 dark:text-amber-200 border-amber-500/30"
                    }`}
                  >
                    <span className="font-mono font-semibold">[{iss.code}]</span>{" "}
                    {iss.message}
                  </div>
                ))}
              </div>
            </div>

            <div className="px-5 py-3.5 border-t border-[var(--border)] bg-[var(--bg-subtle)]/40 flex items-center justify-between gap-3">
              <label className="flex items-center gap-2 text-xs text-[var(--ink-secondary)] cursor-pointer">
                <Switch
                  checked={forceManual}
                  ariaLabel="Force overwrite manual"
                  onChange={async (next) => {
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
                type="button"
                className="btn-primary text-xs py-1.5 px-4"
                disabled={committing || !planPreview?.can_commit}
                onClick={handleCommitPlan}
              >
                {committing ? "Committing…" : "Commit plan"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
