import { useCallback, useEffect, useRef, useState } from "react";
import type { Provider, ProviderProtocol, ToolKind, ToolTabsDto } from "../types";
import {
  addProvider,
  getToolTabs,
  importProvider,
  isToolDirect,
  listProviders,
  probeProviderLatency,
  probeProviderModels,
  removeProvider,
  setToolTabs,
  updateProvider,
  useProvider,
} from "../api";
import { createRequestGate } from "../requestGuard";
import {
  ALL_TOOLS,
  partitionTools,
  resolveToolRailState,
  togglePinnedTool,
} from "../toolRail";
import ProviderForm from "../components/ProviderForm";
import BackupsPanel from "../components/BackupsPanel";
import { useConfirm } from "../components/ConfirmDialog";
import { useToast } from "../components/Toast";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  CopyIcon,
  DownloadIcon,
  PlusIcon,
  RefreshIcon,
  ZapIcon,
} from "../components/Icons";
import { Badge, StatusDot, type Tone } from "../components/ui";

export type LatencyState =
  | { status: "probing" }
  | { status: "ok"; ms: number }
  | { status: "down" };

export interface ToolProbeCache {
  latencies: Record<string, LatencyState>;
  models: Record<string, string[]>;
}

function latencyTone(ms: number): Tone {
  if (ms <= 150) return "accent";
  if (ms <= 350) return "green";
  if (ms <= 800) return "amber";
  return "red";
}

export default function ProvidersPage({
  onTrustChange,
  probeCache,
  onProbeCacheChange,
}: {
  onTrustChange?: () => void;
  probeCache?: Partial<Record<ToolKind, ToolProbeCache>>;
  onProbeCacheChange?: React.Dispatch<
    React.SetStateAction<Partial<Record<ToolKind, ToolProbeCache>>>
  >;
}) {
  const { showToast } = useToast();
  const confirm = useConfirm();
  const [tool, setTool] = useState<ToolKind | null>(null);
  const [visibleTools, setVisibleTools] = useState<ToolKind[]>(["claude", "codex"]);
  const [isAutoMode, setIsAutoMode] = useState(true);
  const [moreOpen, setMoreOpen] = useState(false);
  const [customizingTabs, setCustomizingTabs] = useState(false);
  const [savingTabs, setSavingTabs] = useState(false);
  const moreRef = useRef<HTMLDivElement | null>(null);
  const [list, setList] = useState<Provider[]>([]);
  const [directMode, setDirectMode] = useState(false);
  const [loading, setLoading] = useState(true);
  const [formOpen, setFormOpen] = useState(false);
  const [editing, setEditing] = useState<Provider | null>(null);
  const [localCache, setLocalCache] = useState<Partial<Record<ToolKind, ToolProbeCache>>>({});
  const [probingModels, setProbingModels] = useState<Record<string, boolean>>({});
  const [expandedModelsFor, setExpandedModelsFor] = useState<string | null>(null);
  const loadGate = useRef(createRequestGate());

  const activeCache = probeCache ?? localCache;
  const setCache = onProbeCacheChange ?? setLocalCache;
  const latencies = (tool ? activeCache[tool]?.latencies : undefined) ?? {};
  const modelCache = (tool ? activeCache[tool]?.models : undefined) ?? {};

  const applyToolTabs = useCallback((tabs: ToolTabsDto, pickDefault: boolean) => {
    const rail = resolveToolRailState(tabs);
    setVisibleTools(rail.resolvedVisibleTools);
    setIsAutoMode(rail.isAutoMode);
    if (pickDefault) {
      setTool(rail.defaultTool);
    }
  }, []);

  const syncToolTabs = useCallback(
    async (pickDefault: boolean, isCancelled?: () => boolean) => {
      try {
        const tabs = await getToolTabs();
        if (!isCancelled?.()) {
          applyToolTabs(tabs, pickDefault);
        }
      } catch {
        if (!isCancelled?.() && pickDefault) {
          setTool("claude");
        }
      }
    },
    [applyToolTabs]
  );

  useEffect(() => {
    let cancelled = false;
    void syncToolTabs(true, () => cancelled);
    return () => {
      cancelled = true;
    };
  }, [syncToolTabs]);

  useEffect(() => {
    if (!moreOpen) {
      setCustomizingTabs(false);
      return;
    }
    const onPointerDown = (e: MouseEvent) => {
      if (moreRef.current && !moreRef.current.contains(e.target as Node)) {
        setMoreOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMoreOpen(false);
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [moreOpen]);

  const refresh = useCallback(() => {
    if (!tool) return;
    const seq = loadGate.current.next();
    setLoading(true);
    Promise.all([listProviders(tool), isToolDirect(tool).catch(() => false)])
      .then(([providers, isDirect]) => {
        if (!loadGate.current.isCurrent(seq)) return;
        setList(providers);
        setDirectMode(isDirect);
      })
      .catch((e) => {
        if (loadGate.current.isCurrent(seq)) showToast(String(e), "error");
      })
      .finally(() => {
        if (loadGate.current.isCurrent(seq)) setLoading(false);
      });
  }, [tool, showToast]);

  useEffect(() => {
    if (!tool) return;
    setProbingModels({});
    setExpandedModelsFor(null);
    refresh();
  }, [tool, refresh]);

  const probeOne = async (id: string) => {
    if (!tool) return;
    const provider = list.find((p) => p.id === id);
    if (provider && provider.base_url === null) return;

    const targetTool = tool;
    setCache((prev) => ({
      ...prev,
      [targetTool]: {
        latencies: { ...(prev[targetTool]?.latencies ?? {}), [id]: { status: "probing" } },
        models: prev[targetTool]?.models ?? {},
      },
    }));
    setProbingModels((prev) => ({ ...prev, [id]: true }));
    const [latRes, modRes] = await Promise.allSettled([
      probeProviderLatency(targetTool, id),
      probeProviderModels(targetTool, id),
    ]);
    setCache((prev) => ({
      ...prev,
      [targetTool]: {
        latencies: {
          ...(prev[targetTool]?.latencies ?? {}),
          [id]:
            latRes.status === "fulfilled" && latRes.value !== null
              ? { status: "ok", ms: latRes.value }
              : { status: "down" },
        },
        models:
          modRes.status === "fulfilled"
            ? { ...(prev[targetTool]?.models ?? {}), [id]: modRes.value }
            : prev[targetTool]?.models ?? {},
      },
    }));
    if (modRes.status !== "fulfilled") {
      showToast(`Model probe failed for ${id}: ${modRes.reason}`, "error");
    }
    setProbingModels((prev) => ({ ...prev, [id]: false }));
  };

  const probeAll = async () => {
    await Promise.all(list.map((p) => probeOne(p.id)));
  };

  const switchTo = async (id: string, direct = false) => {
    if (!tool) return;
    if (direct) {
      const ok = await confirm({
        title: `Switch ${tool} to "${id}" in direct mode?`,
        message:
          "Raw upstream API keys will be written directly to the tool config file on disk, bypassing the local gateway. Trust state will change to Direct.",
        confirmLabel: "Switch (Direct)",
        destructive: true,
      });
      if (!ok) return;
    }
    try {
      await useProvider(tool, id, direct);
      showToast(`Switched ${tool} to ${id}${direct ? " (direct)" : ""}`, "success");
      refresh();
      onTrustChange?.();
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const del = async (id: string) => {
    if (!tool) return;
    const ok = await confirm({
      title: `Delete "${id}"?`,
      message: `Remove provider "${id}" from ${tool}? Its stored credentials will no longer be referenced.`,
      confirmLabel: "Delete",
      destructive: true,
    });
    if (!ok) return;
    try {
      await removeProvider(tool, id);
      showToast(`Deleted ${id}`, "success");
      refresh();
      void syncToolTabs(false);
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const doImport = async () => {
    if (!tool) return;
    try {
      const p = await importProvider(tool);
      showToast(p ? `Imported ${p.id}` : "No existing tool config found to import", "success");
      refresh();
      void syncToolTabs(false);
    } catch (e) {
      showToast(String(e), "error");
    }
  };

  const copyModelId = async (modelId: string, label?: string) => {
    try {
      await navigator.clipboard.writeText(modelId);
      showToast(`Copied ${label ?? modelId}`, "success");
    } catch {
      showToast("Clipboard unavailable", "error");
    }
  };

  const onSave = async (input: {
    id: string;
    tool: ToolKind;
    base_url: string | null;
    key: string | null;
    protocol: ProviderProtocol | null;
    extra: unknown;
    official?: boolean;
  }) => {
    if (editing) {
      await updateProvider({ ...input });
      showToast(`Updated ${input.id}`, "success");
    } else {
      await addProvider({ ...input });
      showToast(`Added ${input.id}`, "success");
    }
    refresh();
    void syncToolTabs(false);
  };

  const updateToolTabs = async (next: ToolKind[] | null, successMsg?: string) => {
    setSavingTabs(true);
    try {
      const updated = await setToolTabs(next);
      applyToolTabs(updated, false);
      if (successMsg) showToast(successMsg, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSavingTabs(false);
    }
  };

  const togglePin = (target: ToolKind) =>
    updateToolTabs(togglePinnedTool(visibleTools, target));

  const resetAutoTabs = () => updateToolTabs(null, "Restored automatic tool tabs");

  const activeToolLabel =
    (tool ? ALL_TOOLS.find((t) => t.key === tool)?.label ?? tool : "…");
  const { shown: shownTools, hidden: hiddenTools } = tool
    ? partitionTools(visibleTools, tool)
    : { shown: [], hidden: [] };

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2.5">
            <h1 className="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
              Providers
            </h1>
            {tool && (
              <Badge mono tone="neutral">
                {tool}
              </Badge>
            )}
            {directMode && <Badge tone="amber">Direct mode</Badge>}
          </div>
          <p className="text-[13px] text-[var(--ink-muted)] mt-0.5">
            Manage API upstreams and active routing mode for {activeToolLabel}.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            className="btn-secondary"
            disabled={!tool || list.length === 0}
            onClick={probeAll}
          >
            <RefreshIcon size={13} />
            <span>Probe all</span>
          </button>
          <button
            type="button"
            className="btn-secondary"
            disabled={!tool}
            onClick={doImport}
          >
            <DownloadIcon size={13} />
            <span>Import</span>
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={!tool}
            onClick={() => {
              setEditing(null);
              setFormOpen(true);
            }}
          >
            <PlusIcon size={14} />
            <span>Add provider</span>
          </button>
        </div>
      </div>

      {/* Tool rail */}
      {tool && (
        <div className="console-well p-1 flex flex-wrap items-center gap-1">
          {shownTools.map((t) => {
            const active = tool === t.key;
            return (
              <button
                key={t.key}
                type="button"
                aria-pressed={active}
                data-active={active ? "true" : "false"}
                onClick={() => setTool(t.key)}
                className={`px-3 py-1.5 rounded-md text-[13px] font-medium ${
                  active
                    ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-sm"
                    : "bg-transparent text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
                }`}
              >
                {t.label}
              </button>
            );
          })}

          <div className="relative ml-auto" ref={moreRef}>
            <button
              type="button"
              onClick={() => setMoreOpen((v) => !v)}
              aria-expanded={moreOpen}
              className="inline-flex items-center gap-1 px-2.5 py-1.5 rounded-md text-[13px] font-medium text-[var(--ink-muted)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
            >
              <span>{hiddenTools.length > 0 ? `More (${hiddenTools.length})` : "Tabs"}</span>
              <ChevronDownIcon size={13} />
            </button>

            {moreOpen && (
              <div className="absolute right-0 mt-1.5 w-60 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] shadow-xl z-30 py-1.5">
                {!customizingTabs ? (
                  <>
                    {hiddenTools.length > 0 && (
                      <div className="max-h-64 overflow-y-auto py-0.5">
                        <div className="px-3 py-1 text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
                          More tools
                        </div>
                        {hiddenTools.map((t) => (
                          <button
                            key={t.key}
                            type="button"
                            onClick={() => {
                              setTool(t.key);
                              setMoreOpen(false);
                            }}
                            className="w-full text-left px-3 py-1.5 text-[13px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] flex items-center justify-between"
                          >
                            <span>{t.label}</span>
                            <span className="font-mono text-[11px] text-[var(--ink-muted)]">
                              {t.key}
                            </span>
                          </button>
                        ))}
                      </div>
                    )}
                    <div
                      className={
                        hiddenTools.length > 0
                          ? "border-t border-[var(--border)] mt-1 pt-1"
                          : ""
                      }
                    >
                      <button
                        type="button"
                        onClick={() => setCustomizingTabs(true)}
                        className="w-full text-left px-3 py-1.5 text-[12px] font-medium text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                      >
                        Show / hide tools…
                      </button>
                      {!isAutoMode && (
                        <button
                          type="button"
                          disabled={savingTabs}
                          onClick={resetAutoTabs}
                          className="w-full text-left px-3 py-1.5 text-[12px] text-[var(--accent-ink)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
                        >
                          Reset to auto
                        </button>
                      )}
                    </div>
                  </>
                ) : (
                  <div>
                    <div className="px-3 py-1 flex items-center justify-between border-b border-[var(--border)]">
                      <span className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
                        Visible tabs
                      </span>
                      <button
                        type="button"
                        onClick={() => setCustomizingTabs(false)}
                        className="text-[11px] text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
                      >
                        Done
                      </button>
                    </div>
                    <div className="max-h-64 overflow-y-auto py-1">
                      {ALL_TOOLS.map((t) => {
                        const checked = visibleTools.includes(t.key);
                        return (
                          <label
                            key={t.key}
                            className="flex items-center justify-between px-3 py-1.5 text-[13px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                          >
                            <span className="flex items-center gap-2">
                              <input
                                type="checkbox"
                                checked={checked}
                                disabled={savingTabs}
                                onChange={() => togglePin(t.key)}
                                className="rounded border-[var(--border)]"
                              />
                              <span>{t.label}</span>
                            </span>
                            {t.key === tool && (
                              <span className="text-[10px] text-[var(--ink-muted)]">
                                current
                              </span>
                            )}
                          </label>
                        );
                      })}
                    </div>
                    {!isAutoMode && (
                      <div className="border-t border-[var(--border)] pt-1">
                        <button
                          type="button"
                          disabled={savingTabs}
                          onClick={resetAutoTabs}
                          className="w-full text-left px-3 py-1.5 text-[12px] text-[var(--accent-ink)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
                        >
                          Reset to auto
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Providers table */}
      <div className="console-panel overflow-hidden">
        {loading ? (
          <div className="p-8 text-center text-[13px] text-[var(--ink-muted)]">
            Loading providers…
          </div>
        ) : list.length === 0 ? (
          <div className="p-10 text-center space-y-3">
            <div className="text-[14px] font-medium text-[var(--ink-primary)]">
              No providers configured for {activeToolLabel}
            </div>
            <p className="text-[13px] text-[var(--ink-muted)] max-w-md mx-auto">
              Import your existing {activeToolLabel} configuration or add an API provider to start switching.
            </p>
            <div className="flex justify-center gap-2 pt-1">
              <button type="button" className="btn-secondary" onClick={doImport}>
                Import from tool
              </button>
              <button
                type="button"
                className="btn-primary"
                onClick={() => {
                  setEditing(null);
                  setFormOpen(true);
                }}
              >
                Add provider
              </button>
            </div>
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-[13px] border-collapse">
              <thead>
                <tr className="border-b border-[var(--border)] bg-[var(--bg-subtle)]/60 text-left text-xs font-medium text-[var(--ink-muted)]">
                  <th className="py-2.5 pl-4 pr-3 w-24">Status</th>
                  <th className="py-2.5 pr-4 min-w-[150px] whitespace-nowrap">Provider</th>
                  <th className="py-2.5 pr-4">Endpoint</th>
                  <th className="py-2.5 pr-4">Health &amp; catalog</th>
                  <th className="py-2.5 pl-2 pr-4 text-right">Actions</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--border)]">
                {list.map((p) => {
                  const lat = latencies[p.id];
                  const models = modelCache[p.id];
                  const isProbingModels = probingModels[p.id];
                  const expanded = expandedModelsFor === p.id;
                  return (
                    <tr
                      key={`${p.tool}/${p.id}`}
                      className={`transition-colors ${
                        p.is_active
                          ? "bg-[var(--accent-soft)]/35"
                          : "hover:bg-[var(--bg-hover)]/70"
                      }`}
                    >
                      <td className="py-3 pl-4 pr-3 align-top">
                        {p.is_active ? (
                          <Badge tone="green">
                            <StatusDot tone="green" />
                            <span>Active</span>
                          </Badge>
                        ) : (
                          <span className="inline-flex items-center gap-1.5 text-xs text-[var(--ink-muted)] pl-1">
                            <StatusDot tone="idle" />
                            <span>Standby</span>
                          </span>
                        )}
                      </td>
                      <td className="py-3 pr-4 align-top whitespace-nowrap">
                        <div
                          className="font-mono font-medium text-[var(--ink-primary)] whitespace-nowrap"
                          title={p.id}
                        >
                          {p.id}
                        </div>
                        <div className="flex items-center gap-1.5 mt-1">
                          {p.base_url === null && <Badge tone="neutral">official</Badge>}
                          {p.protocol && (
                            <Badge mono tone="neutral">
                              {p.protocol.toLowerCase()}
                            </Badge>
                          )}
                        </div>
                      </td>
                      <td className="py-3 pr-4 align-top">
                        <div
                          className="font-mono text-xs text-[var(--ink-secondary)] max-w-[210px] xl:max-w-[260px] truncate"
                          title={p.base_url ?? "Official first-party login"}
                        >
                          {p.base_url ?? "Official login"}
                        </div>
                      </td>
                      <td className="py-3 pr-4 align-top">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {lat?.status === "probing" && (
                            <span className="text-xs text-[var(--ink-muted)]">Probing…</span>
                          )}
                          {lat?.status === "ok" && (
                            <Badge mono tone={latencyTone(lat.ms)}>
                              <ZapIcon size={11} />
                              <span>{lat.ms}ms</span>
                            </Badge>
                          )}
                          {lat?.status === "down" && <Badge tone="red">Unreachable</Badge>}
                          {models && (
                            <button
                              type="button"
                              onClick={() => setExpandedModelsFor(expanded ? null : p.id)}
                              title="Inspect and copy probed model IDs"
                              className="inline-flex items-center gap-1 px-2 py-0.5 text-[11px] font-mono font-medium rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:border-[var(--border-strong)] transition-colors"
                            >
                              <span>{models.length} models</span>
                              {expanded ? (
                                <ChevronDownIcon size={11} />
                              ) : (
                                <ChevronRightIcon size={11} />
                              )}
                            </button>
                          )}
                          {isProbingModels && !models && (
                            <span className="text-xs text-[var(--ink-muted)]">Catalog…</span>
                          )}
                          {!lat && !models && !isProbingModels && (
                            <span className="text-xs text-[var(--ink-muted)]">—</span>
                          )}
                        </div>
                        {expanded && models && models.length > 0 && (
                          <div className="mt-2.5 p-2.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]/70 max-h-40 overflow-y-auto space-y-2">
                            <div className="flex items-center justify-between text-[11px] text-[var(--ink-muted)] pb-1.5 border-b border-[var(--border)]">
                              <span>Click any model ID to copy</span>
                              <button
                                type="button"
                                className="inline-flex items-center gap-1 font-medium text-[var(--accent-ink)] hover:underline"
                                onClick={() =>
                                  void copyModelId(models.join("\n"), `${models.length} models`)
                                }
                              >
                                <CopyIcon size={11} />
                                <span>Copy all</span>
                              </button>
                            </div>
                            <div className="flex flex-wrap gap-1">
                              {models.map((m) => (
                                <button
                                  key={m}
                                  type="button"
                                  onClick={() => void copyModelId(m)}
                                  className="text-[11px] px-2 py-0.5 rounded-md bg-[var(--bg-surface)] border border-[var(--border)] hover:border-[var(--accent)] text-[var(--ink-primary)] font-mono transition-colors"
                                >
                                  {m}
                                </button>
                              ))}
                            </div>
                          </div>
                        )}
                      </td>
                      <td className="py-3 pl-2 pr-4 align-top text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1">
                          {p.base_url !== null && (
                            <button
                              type="button"
                              className="btn-ghost"
                              onClick={() => probeOne(p.id)}
                            >
                              Probe
                            </button>
                          )}
                          {!p.is_active && (
                            <>
                              <button
                                type="button"
                                className="btn-secondary py-1 px-2.5 text-xs"
                                onClick={() => switchTo(p.id, false)}
                              >
                                Switch
                              </button>
                              <button
                                type="button"
                                className="btn-ghost"
                                onClick={() => switchTo(p.id, true)}
                                title="Write raw API key to tool config (bypasses proxy)"
                              >
                                Direct
                              </button>
                            </>
                          )}
                          <button
                            type="button"
                            className="btn-ghost"
                            onClick={() => {
                              setEditing(p);
                              setFormOpen(true);
                            }}
                          >
                            Edit
                          </button>
                          {!p.is_active && (
                            <button
                              type="button"
                              className="btn-ghost text-[var(--danger)] hover:text-[var(--danger)] disabled:text-[var(--ink-disabled)]"
                              onClick={() => del(p.id)}
                            >
                              Delete
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {tool && (
        <BackupsPanel
          tool={tool}
          onRestored={() => {
            refresh();
            onTrustChange?.();
          }}
        />
      )}

      {formOpen && tool && (
        <ProviderForm
          tool={tool}
          editing={editing}
          cachedModels={editing ? modelCache[editing.id] ?? [] : []}
          onClose={() => setFormOpen(false)}
          onSave={onSave}
        />
      )}
    </div>
  );
}
