import { useCallback, useEffect, useState } from "react";
import type { ProxyFlagsDto, ProxyFlagsInput, ProxyStatus } from "../types";
import {
  getProxyFlags,
  proxyRestart,
  proxyStart,
  proxyStatus,
  proxyStop,
  setProxyFlags,
} from "../api";
import { circuitBadge } from "../observability";
import RoutesEditor from "../components/RoutesEditor";
import ModelMapEditor from "../components/ModelMapEditor";
import { useToast } from "../components/Toast";
import {
  AlertTriangleIcon,
  PlayIcon,
  RefreshIcon,
  SquareIcon,
} from "../components/Icons";
import { Badge, SegmentedControl, StatusDot, Switch } from "../components/ui";

type ProxyTab = "overview" | "routes" | "matrix";

const FLAG_ITEMS: {
  key: keyof ProxyFlagsDto;
  label: string;
  description: string;
}[] = [
  {
    key: "routing_v2_exec",
    label: "Tier Routing v2 execution",
    description:
      "Execute per-tool tier matrix and model overrides authoritatively instead of static route order.",
  },
  {
    key: "smart_enabled",
    label: "Smart Fader",
    description:
      "Route lightweight tasks (triage, checks, small edits) local-first and heavy refactors cloud-first.",
  },
  {
    key: "failover_4xx",
    label: "4xx failover",
    description:
      "Fail over to backup providers on qualifying 4xx errors (401, 403, model rejection) in addition to 429 and 5xx.",
  },
  {
    key: "handover_auto_inject",
    label: "Handover auto-inject",
    description:
      "Inject compact session context automatically on the next request after switching models mid-session.",
  },
];

export default function ProxyPage({ onStatusChange }: { onStatusChange?: () => void }) {
  const { showToast } = useToast();
  const [subTab, setSubTab] = useState<ProxyTab>("overview");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState(24860);
  const [authToken, setAuthToken] = useState("");
  const [status, setStatus] = useState<ProxyStatus | null>(null);
  const [flags, setFlags] = useState<ProxyFlagsDto | null>(null);
  const [savingFlag, setSavingFlag] = useState<keyof ProxyFlagsDto | null>(null);
  const [busy, setBusy] = useState(false);

  const fetchStatus = useCallback(() => {
    proxyStatus()
      .then(setStatus)
      .catch((e) => showToast(String(e), "error"));
  }, [showToast]);

  const fetchFlags = useCallback(() => {
    getProxyFlags()
      .then(setFlags)
      .catch((e) => showToast(String(e), "error"));
  }, [showToast]);

  useEffect(() => {
    fetchStatus();
    fetchFlags();
  }, [fetchStatus, fetchFlags]);

  useEffect(() => {
    if (!status?.running) return;
    const t = setInterval(fetchStatus, 2000);
    return () => clearInterval(t);
  }, [status?.running, fetchStatus]);

  const toggleFlag = async (key: keyof ProxyFlagsDto, nextValue: boolean) => {
    setSavingFlag(key);
    try {
      const payload: ProxyFlagsInput = { [key]: nextValue };
      const updated = await setProxyFlags(payload);
      setFlags(updated);
      const label = FLAG_ITEMS.find((i) => i.key === key)?.label ?? key;
      showToast(`${label}: ${nextValue ? "On" : "Off"}`, "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSavingFlag(null);
    }
  };

  const start = async () => {
    setBusy(true);
    try {
      const s = await proxyStart(host, port, authToken.trim() || null);
      setStatus(s);
      showToast(`Proxy started on :${port}`, "success");
      onStatusChange?.();
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const stop = async () => {
    setBusy(true);
    try {
      const s = await proxyStop();
      setStatus(s);
      showToast("Proxy stopped", "success");
      onStatusChange?.();
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const restart = async () => {
    setBusy(true);
    try {
      const s = await proxyRestart();
      setStatus(s);
      showToast("Proxy restarted", "success");
      onStatusChange?.();
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const running = status?.running ?? false;
  const managed = status?.managed ?? false;
  const authError = status?.auth_error ?? false;

  return (
    <div className="space-y-5">
      {/* Page header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2.5">
            <h1 className="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
              Local proxy
            </h1>
            {!running ? (
              <Badge tone="neutral">
                <StatusDot tone="idle" />
                <span>Stopped</span>
              </Badge>
            ) : authError ? (
              <Badge tone="amber">
                <StatusDot tone="amber" />
                <span>Auth mismatch</span>
              </Badge>
            ) : (
              <Badge tone="green" mono>
                <StatusDot tone="green" pulse />
                <span>
                  {status?.host}:{status?.port}
                  {status?.auth_enabled ? " (auth)" : ""}
                  {managed ? "" : " external"}
                </span>
              </Badge>
            )}
          </div>
          <p className="text-[13px] text-[var(--ink-muted)] mt-0.5">
            Control the local gateway daemon, live routing switches, failover chains, and tier matrix.
          </p>
        </div>

        <div className="flex items-center gap-2">
          {running ? (
            <>
              <button
                key="restart"
                type="button"
                className="btn-secondary"
                disabled={!managed || busy}
                onClick={restart}
                title={
                  managed
                    ? "Restart managed OS daemon"
                    : "External proxy process cannot be restarted from Xfade"
                }
              >
                <RefreshIcon size={13} className={busy ? "animate-spin" : ""} />
                <span>Restart</span>
              </button>
              <button
                key="stop"
                type="button"
                className="btn-danger"
                disabled={!managed || busy}
                onClick={stop}
                title={
                  managed
                    ? "Stop managed OS daemon"
                    : "External proxy process was started outside OS service"
                }
              >
                <SquareIcon size={11} />
                <span>Stop</span>
              </button>
            </>
          ) : (
            <button
              key="start"
              type="button"
              className="btn-primary"
              disabled={busy}
              onClick={start}
            >
              <PlayIcon size={12} />
              <span>Start proxy</span>
            </button>
          )}
        </div>
      </div>

      {/* Auth mismatch alert banner */}
      {running && authError && (
        <div className="rounded-lg border border-amber-500/35 bg-[var(--warning-soft)] px-4 py-3 flex items-start gap-3 text-[13px] text-amber-800 dark:text-amber-200">
          <AlertTriangleIcon size={16} className="shrink-0 mt-0.5 text-amber-500" />
          <div>
            <div className="font-medium">
              Running on {status?.host}:{status?.port} — auth token mismatch
            </div>
            <div className="text-xs opacity-85 mt-0.5">
              The daemon rejected the token in <code className="font-mono">daemon.json</code> /{" "}
              <code className="font-mono">auth_token</code>. Restart the managed daemon or align the configured bearer token.
            </div>
          </div>
        </div>
      )}

      {/* Sub-navigation bar */}
      <div className="flex items-center justify-between gap-3 flex-wrap">
        <SegmentedControl
          ariaLabel="Proxy sections"
          value={subTab}
          onChange={setSubTab}
          options={[
            { value: "overview", label: "Overview & behavior" },
            { value: "routes", label: "Failover routes" },
            { value: "matrix", label: "Routing matrix" },
          ]}
        />
      </div>

      {subTab === "overview" && (
        <div className="space-y-4">
          {/* Listener parameters */}
          <div className="console-panel p-4">
            <div className="text-[13px] font-semibold text-[var(--ink-primary)] mb-3">
              Listener configuration
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-12 gap-3">
              <div className="sm:col-span-4">
                <label className="block text-xs text-[var(--ink-muted)] mb-1">Host</label>
                <input
                  className="console-input w-full font-mono"
                  value={host}
                  disabled={running}
                  onChange={(e) => setHost(e.target.value)}
                />
              </div>
              <div className="sm:col-span-2">
                <label className="block text-xs text-[var(--ink-muted)] mb-1">Port</label>
                <input
                  className="console-input w-full font-mono tabular-nums"
                  type="number"
                  value={port}
                  disabled={running}
                  onChange={(e) => setPort(Number(e.target.value))}
                />
              </div>
              <div className="sm:col-span-6">
                <label className="block text-xs text-[var(--ink-muted)] mb-1">
                  Auth token (optional)
                </label>
                <input
                  className="console-input w-full font-mono"
                  type="password"
                  value={authToken}
                  disabled={running}
                  onChange={(e) => setAuthToken(e.target.value)}
                  placeholder="No static bearer token required if left blank"
                />
              </div>
            </div>
          </div>

          {/* Live Proxy Behavior switches */}
          <div className="console-panel p-4">
            <div className="flex items-center justify-between gap-2 mb-3">
              <div>
                <h2 className="text-[13px] font-semibold text-[var(--ink-primary)]">
                  Proxy behavior
                </h2>
                <p className="text-xs text-[var(--ink-muted)] mt-0.5">
                  Live SQLite routing switches — applied on the next request without restarting the daemon.
                </p>
              </div>
            </div>
            {flags ? (
              <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                {FLAG_ITEMS.map((item) => {
                  const checked = flags[item.key];
                  const isSaving = savingFlag === item.key;
                  return (
                    <div
                      key={item.key}
                      className="console-well p-3.5 flex items-start justify-between gap-3"
                    >
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="text-[13px] font-medium text-[var(--ink-primary)]">
                            {item.label}
                          </span>
                          <Badge tone={checked ? "green" : "neutral"} mono>
                            {checked ? "ON" : "OFF"}
                          </Badge>
                        </div>
                        <p className="text-xs text-[var(--ink-muted)] mt-1 leading-relaxed">
                          {item.description}
                        </p>
                      </div>
                      <div className="pt-0.5">
                        <Switch
                          checked={checked}
                          disabled={isSaving}
                          ariaLabel={item.label}
                          onChange={(next) => void toggleFlag(item.key, next)}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="text-xs text-[var(--ink-muted)] py-2">Loading switches…</div>
            )}
          </div>

          {/* Circuit breakers */}
          <div className="console-panel overflow-hidden">
            <div className="px-4 py-3 border-b border-[var(--border)] flex items-center justify-between">
              <div>
                <h2 className="text-[13px] font-semibold text-[var(--ink-primary)]">
                  Circuit breakers
                </h2>
                <p className="text-xs text-[var(--ink-muted)] mt-0.5">
                  Live per-tool provider failure counters and cooldown windows.
                </p>
              </div>
              {running && status && (
                <Badge mono tone="neutral">
                  {status.circuits.length} tracked
                </Badge>
              )}
            </div>
            {!running ? (
              <div className="px-4 py-6 text-center text-xs text-[var(--ink-muted)]">
                Start the local proxy to inspect live circuit breaker state.
              </div>
            ) : status && status.circuits.length > 0 ? (
              <table className="w-full text-[13px] border-collapse">
                <thead>
                  <tr className="bg-[var(--bg-subtle)]/60 border-b border-[var(--border)] text-left text-xs font-medium text-[var(--ink-muted)]">
                    <th className="py-2 pl-4 pr-4">Provider</th>
                    <th className="py-2 pr-4">State</th>
                    <th className="py-2 pr-4 text-right">Consecutive fails</th>
                    <th className="py-2 pl-2 pr-4 text-right">Cooldown remaining</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[var(--border)]">
                  {status.circuits.map((c) => {
                    const badge = circuitBadge(c);
                    return (
                      <tr key={c.provider_id} className="hover:bg-[var(--bg-hover)]/60">
                        <td className="py-2.5 pl-4 pr-4 font-mono text-xs text-[var(--ink-primary)]">
                          {c.provider_id}
                        </td>
                        <td className="py-2.5 pr-4">
                          <Badge tone={badge.tone}>{badge.label}</Badge>
                        </td>
                        <td className="py-2.5 pr-4 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]">
                          {c.fails}
                        </td>
                        <td className="py-2.5 pl-2 pr-4 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]">
                          {c.cooldown_remaining_secs != null
                            ? `${c.cooldown_remaining_secs}s`
                            : "—"}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            ) : (
              <div className="px-4 py-6 text-center text-xs text-[var(--ink-muted)]">
                All circuits healthy — no recent upstream failures recorded.
              </div>
            )}
          </div>
        </div>
      )}

      {subTab === "routes" && <RoutesEditor />}
      {subTab === "matrix" && <ModelMapEditor />}
    </div>
  );
}
