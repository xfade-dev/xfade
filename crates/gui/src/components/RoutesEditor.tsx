import { useCallback, useEffect, useRef, useState } from "react";
import type { Provider } from "../types";
import {
  clearRoutes,
  getRoutes,
  getToolRoutes,
  listProviders,
  setRoutes as setRoutesApi,
  setToolRoutes as setToolRoutesApi,
} from "../api";
import { createRequestGate } from "../requestGuard";
import { useConfirm } from "./ConfirmDialog";
import ExplainRouteBar from "./ExplainRouteBar";
import ModelCombobox from "./ModelCombobox";
import { useToast } from "./Toast";
import { ArrowDownIcon, ArrowUpIcon } from "./Icons";
import { Badge, Switch } from "./ui";

const ROUTE_TOOLS = [
  "__global__",
  "claude",
  "codex",
  "opencode",
  "omp",
  "aider",
  "cline",
  "agy",
  "pi",
  "openclaw",
  "hermes",
];

export default function RoutesEditor() {
  const { showToast } = useToast();
  const confirm = useConfirm();
  const [selectedTool, setSelectedTool] = useState<string>("__global__");
  const [allIds, setAllIds] = useState<string[]>([]);
  const [routes, setRoutes] = useState<string[]>([]);
  const [routeModels, setRouteModels] = useState<Record<string, string>>({});
  const [modelOverride, setModelOverride] = useState("");
  const [targetProtocol, setTargetProtocol] = useState("chat");
  const [saving, setSaving] = useState(false);
  const [explainVersion, setExplainVersion] = useState(0);
  const loadGate = useRef(createRequestGate());

  const load = useCallback(() => {
    const seq = loadGate.current.next();
    const fetchRoutes =
      selectedTool === "__global__" ? getRoutes() : getToolRoutes(selectedTool);
    Promise.all([listProviders(), fetchRoutes])
      .then(([providers, r]) => {
        if (!loadGate.current.isCurrent(seq)) return;
        const uniqueIds = Array.from(
          new Set(providers.map((p: Provider) => p.id))
        ).sort();
        setAllIds(uniqueIds);
        if (r) {
          setRoutes(r.routes);
          setRouteModels(r.route_models ?? {});
          setModelOverride(r.model_override ?? "");
          setTargetProtocol(r.target_protocol || "chat");
        } else {
          setRoutes([]);
          setRouteModels({});
          setModelOverride("");
          setTargetProtocol("chat");
        }
      })
      .catch((e) => {
        if (loadGate.current.isCurrent(seq)) showToast(String(e), "error");
      });
  }, [selectedTool, showToast]);

  useEffect(() => {
    load();
  }, [load]);

  const toggle = (id: string, enabled: boolean) => {
    if (enabled) {
      if (!routes.includes(id)) setRoutes([...routes, id]);
    } else {
      setRoutes(routes.filter((r) => r !== id));
    }
  };

  const move = (id: string, dir: -1 | 1) => {
    const i = routes.indexOf(id);
    if (i < 0) return;
    const j = i + dir;
    if (j < 0 || j >= routes.length) return;
    const next = [...routes];
    [next[i], next[j]] = [next[j], next[i]];
    setRoutes(next);
  };

  const setUpstreamModel = (id: string, val: string) => {
    setRouteModels((prev) => {
      const next = { ...prev };
      if (val.trim()) {
        next[id] = val;
      } else {
        delete next[id];
      }
      return next;
    });
  };

  const save = async () => {
    setSaving(true);
    try {
      if (selectedTool === "__global__") {
        if (routes.length === 0) {
          await clearRoutes();
          setRouteModels({});
          setModelOverride("");
          setTargetProtocol("chat");
          setExplainVersion((v) => v + 1);
          showToast("Global routes cleared", "success");
          return;
        }
        const cleanedModels: Record<string, string> = {};
        for (const id of routes) {
          const m = routeModels[id]?.trim();
          if (m) cleanedModels[id] = m;
        }
        await setRoutesApi(
          routes,
          modelOverride.trim() || null,
          targetProtocol,
          cleanedModels
        );
      } else {
        await setToolRoutesApi(
          selectedTool,
          routes,
          modelOverride.trim() || null,
          targetProtocol
        );
      }
      setExplainVersion((v) => v + 1);
      showToast("Routes saved (takes effect immediately)", "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSaving(false);
    }
  };

  const clear = async () => {
    const scopeLabel =
      selectedTool === "__global__" ? "global routes" : `routes for ${selectedTool}`;
    const ok = await confirm({
      title: "Clear failover routes?",
      message: `Remove all configured ${scopeLabel}?`,
      confirmLabel: "Clear routes",
      destructive: true,
    });
    if (!ok) return;
    setSaving(true);
    try {
      if (selectedTool === "__global__") {
        await clearRoutes();
      } else {
        await setToolRoutesApi(selectedTool, [], null, "chat");
      }
      setRoutes([]);
      setRouteModels({});
      setModelOverride("");
      setTargetProtocol("chat");
      setExplainVersion((v) => v + 1);
      showToast(`Cleared ${scopeLabel}`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSaving(false);
    }
  };

  const disabledIds = allIds.filter((id) => !routes.includes(id));
  const orderedIds = [...routes, ...disabledIds];

  return (
    <div className="console-panel overflow-hidden">
      <div className="p-4 border-b border-[var(--border)] flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-[14px] font-semibold text-[var(--ink-primary)]">
            Failover routes
          </h2>
          <p className="text-xs text-[var(--ink-muted)] mt-0.5">
            Enable upstreams, order failover priority, and bind optional per-route models.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <select
            className="console-input font-mono text-xs"
            value={selectedTool}
            onChange={(e) => setSelectedTool(e.target.value)}
          >
            {ROUTE_TOOLS.map((t) => (
              <option key={t} value={t}>
                {t === "__global__" ? "Global (fallback)" : t}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn-ghost text-[var(--danger)] hover:text-[var(--danger)] disabled:text-[var(--ink-disabled)]"
            disabled={saving}
            onClick={clear}
          >
            Clear
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={saving}
            onClick={save}
          >
            {saving ? "Saving…" : "Save routes"}
          </button>
        </div>
      </div>

      <div className="p-4 space-y-4">
        {selectedTool === "__global__" && (
          <div className="rounded-lg border border-amber-500/30 bg-[var(--warning-soft)] px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
            Tools with their own per-tool routes use those routes instead of this global fallback chain.
          </div>
        )}

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div>
            <label className="block text-xs text-[var(--ink-muted)] mb-1">
              Target protocol
            </label>
            <select
              className="console-input w-full"
              value={targetProtocol}
              onChange={(e) => setTargetProtocol(e.target.value)}
            >
              <option value="chat">chat (OpenAI)</option>
              <option value="messages">messages (Anthropic)</option>
            </select>
          </div>
          <div>
            <label className="block text-xs text-[var(--ink-muted)] mb-1">
              Global model override (optional)
            </label>
            <input
              className="console-input w-full font-mono"
              value={modelOverride}
              onChange={(e) => setModelOverride(e.target.value)}
              placeholder="No override"
            />
          </div>
        </div>
      </div>

      {orderedIds.length === 0 ? (
        <div className="px-4 pb-6 text-center text-xs text-[var(--ink-muted)]">
          No providers configured yet. Add providers first to assemble a failover chain.
        </div>
      ) : (
        <div className="border-t border-[var(--border)] overflow-x-auto">
          <table className="w-full text-[13px] border-collapse">
            <thead>
              <tr className="bg-[var(--bg-subtle)]/60 border-b border-[var(--border)] text-left text-xs font-medium text-[var(--ink-muted)]">
                <th className="py-2 pl-4 pr-3 w-16">Route</th>
                <th className="py-2 pr-3 w-32">Priority</th>
                <th className="py-2 pr-3">Provider</th>
                <th className="py-2 pr-3">Upstream model</th>
                <th className="py-2 pl-2 pr-4 text-right w-24">Order</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--border)]">
              {orderedIds.map((id) => {
                const idx = routes.indexOf(id);
                const enabled = idx >= 0;
                return (
                  <tr
                    key={id}
                    className={
                      enabled ? "hover:bg-[var(--bg-hover)]/60" : "opacity-65"
                    }
                  >
                    <td className="py-2.5 pl-4 pr-3">
                      <Switch
                        checked={enabled}
                        ariaLabel={`Enable ${id}`}
                        onChange={(next) => toggle(id, next)}
                      />
                    </td>
                    <td className="py-2.5 pr-3">
                      {!enabled ? (
                        <span className="text-xs text-[var(--ink-muted)]">—</span>
                      ) : idx === 0 ? (
                        <Badge tone="accent">Primary</Badge>
                      ) : (
                        <Badge tone="neutral" mono>
                          Fallback #{idx}
                        </Badge>
                      )}
                    </td>
                    <td className="py-2.5 pr-3 font-mono font-medium text-[var(--ink-primary)]">
                      {id}
                    </td>
                    <td className="py-2.5 pr-3">
                      {enabled && selectedTool === "__global__" ? (
                        <ModelCombobox
                          providerId={id}
                          value={routeModels[id] ?? ""}
                          ariaLabel={`Upstream model for ${id}`}
                          className="py-1 text-xs"
                          placeholder="(default)"
                          onChange={(val) => setUpstreamModel(id, val)}
                        />
                      ) : (
                        <input
                          className="console-input w-full py-1 text-xs font-mono"
                          value={routeModels[id] ?? ""}
                          disabled={!enabled || selectedTool !== "__global__"}
                          title={
                            selectedTool === "__global__"
                              ? undefined
                              : "Per-route upstream model is configured under Global (fallback)"
                          }
                          onChange={(e) => setUpstreamModel(id, e.target.value)}
                          placeholder={
                            selectedTool === "__global__" ? "(default)" : "(global only)"
                          }
                        />
                      )}
                    </td>
                    <td className="py-2.5 pl-2 pr-4 text-right whitespace-nowrap">
                      <div className="inline-flex items-center gap-1">
                        <button
                          type="button"
                          aria-label={`Move ${id} up`}
                          className="p-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] disabled:opacity-30"
                          disabled={!enabled || idx === 0}
                          onClick={() => move(id, -1)}
                        >
                          <ArrowUpIcon size={12} />
                        </button>
                        <button
                          type="button"
                          aria-label={`Move ${id} down`}
                          className="p-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] disabled:opacity-30"
                          disabled={!enabled || idx === routes.length - 1}
                          onClick={() => move(id, 1)}
                        >
                          <ArrowDownIcon size={12} />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      <div className="p-4 border-t border-[var(--border)]">
        <ExplainRouteBar
          tool={selectedTool === "__global__" ? "*" : selectedTool}
          refreshKey={explainVersion}
          savedNote="reflects saved config"
        />
      </div>
    </div>
  );
}
