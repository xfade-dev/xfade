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

const FLAG_ITEMS: {
  key: keyof ProxyFlagsDto;
  label: string;
  description: string;
}[] = [
  {
    key: "routing_v2_exec",
    label: "Tier Routing v2 Execution",
    description:
      "Execute per-tool tier matrix & model overrides authoritatively (disable to fall back to legacy route order).",
  },
  {
    key: "smart_enabled",
    label: "Smart Fader",
    description:
      "Route light intents (error triage, checks, small edits) local-first and heavy intents cloud-first.",
  },
  {
    key: "failover_4xx",
    label: "4xx Failover",
    description:
      "Fail over to fallback providers on qualifying 4xx responses (401/403/model rejection) in addition to 429/5xx.",
  },
  {
    key: "handover_auto_inject",
    label: "Handover Auto-Inject",
    description:
      "Automatically inject handover context summaries into the next request after a mid-session model switch.",
  },
];

export default function ProxyPage({ onStatusChange }: { onStatusChange?: () => void }) {
  const { showToast } = useToast();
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
      showToast(`${label}: ${nextValue ? "ON" : "OFF"} (immediate)`, "success");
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
      showToast(`Proxy started :${port}`, "success");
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
    <div className="space-y-4">
      <div className="border rounded p-4 bg-white">
        <h2 className="text-lg font-semibold mb-3">Local proxy</h2>
        <div className="flex items-center gap-3 flex-wrap">
          <div>
            <label className="block text-xs text-gray-500">Host</label>
            <input
              className="border rounded px-2 py-1 text-sm w-32"
              value={host}
              disabled={running}
              onChange={(e) => setHost(e.target.value)}
            />
          </div>
          <div>
            <label className="block text-xs text-gray-500">Port</label>
            <input
              className="border rounded px-2 py-1 text-sm w-20"
              type="number"
              value={port}
              disabled={running}
              onChange={(e) => setPort(Number(e.target.value))}
            />
          </div>
          <div className="flex-1 min-w-[180px]">
            <label className="block text-xs text-gray-500">Auth Token (optional)</label>
            <input
              className="border rounded px-2 py-1 text-sm w-full"
              type="password"
              value={authToken}
              disabled={running}
              onChange={(e) => setAuthToken(e.target.value)}
              placeholder="(no auth check if unset)"
            />
          </div>
          <div className="self-end flex gap-2">
            {running ? (
              <>
                <button
                  className="px-3 py-1.5 text-sm rounded border bg-white hover:bg-gray-50 disabled:opacity-40"
                  disabled={!managed || busy}
                  onClick={restart}
                  title={
                    managed
                      ? "Restart OS daemon"
                      : "External proxy process cannot be restarted from GUI"
                  }
                >
                  Restart
                </button>
                <button
                  className="px-4 py-1.5 text-sm rounded bg-red-600 text-white disabled:opacity-40"
                  disabled={!managed || busy}
                  onClick={stop}
                  title={
                    managed
                      ? "Stop OS daemon"
                      : "External proxy process was started outside OS service"
                  }
                >
                  Stop
                </button>
              </>
            ) : (
              <button
                className="px-4 py-1.5 text-sm rounded bg-emerald-600 text-white disabled:opacity-40"
                disabled={busy}
                onClick={start}
              >
                Start
              </button>
            )}
          </div>
        </div>
        <div className="mt-3 flex items-center gap-2 text-sm">
          <span
            className={`inline-block w-2.5 h-2.5 rounded-full ${
              !running
                ? "bg-gray-300"
                : authError
                  ? "bg-amber-500"
                  : "bg-emerald-500"
            }`}
          />
          {!running ? (
            "Stopped"
          ) : authError ? (
            <span className="text-amber-700">
              Running {status?.host}:{status?.port} — auth token mismatch (check daemon.json / auth_token)
              {managed ? "" : " (external)"}
            </span>
          ) : (
            `Running ${status?.host}:${status?.port}${status?.auth_enabled ? " (auth)" : ""}${
              managed ? "" : " (external)"
            }`
          )}
        </div>

        {running && status && status.circuits.length > 0 && (
          <div className="mt-4">
            <div className="text-xs text-gray-500 mb-1">Circuit status</div>
            <table className="text-sm">
              <thead className="text-left text-gray-400">
                <tr>
                  <th className="pr-4 py-1">provider</th>
                  <th className="pr-4 py-1">state</th>
                  <th className="pr-4 py-1">fails</th>
                  <th className="pr-4 py-1">Cooldown remaining (s)</th>
                </tr>
              </thead>
              <tbody>
                {status.circuits.map((c) => {
                  const badge = circuitBadge(c);
                  const pillCls =
                    badge.tone === "red"
                      ? "bg-red-100 text-red-700"
                      : badge.tone === "amber"
                        ? "bg-amber-100 text-amber-800"
                        : "bg-emerald-100 text-emerald-700";
                  return (
                    <tr key={c.provider_id} className="font-mono">
                      <td className="pr-4 py-1">{c.provider_id}</td>
                      <td className="pr-4 py-1">
                        <span className={`px-1.5 py-0.5 rounded text-xs font-sans font-medium ${pillCls}`}>
                          {badge.label}
                        </span>
                      </td>
                      <td className="pr-4 py-1">{c.fails}</td>
                      <td className="pr-4 py-1">
                        {c.cooldown_remaining_secs ?? "—"}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <div className="border rounded p-4 bg-white">
        <div className="mb-3">
          <h3 className="font-semibold">Proxy Behavior</h3>
          <p className="text-xs text-gray-400">
            Live SQLite routing switches; changes take effect on the next request without restarting the daemon.
          </p>
        </div>
        {flags ? (
          <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
            {FLAG_ITEMS.map((item) => {
              const checked = flags[item.key];
              const isSaving = savingFlag === item.key;
              return (
                <label
                  key={item.key}
                  className="flex items-start gap-2.5 text-sm text-gray-700 bg-gray-50 border rounded p-3 cursor-pointer"
                >
                  <input
                    type="checkbox"
                    className="mt-0.5"
                    checked={checked}
                    disabled={isSaving}
                    onChange={(e) => void toggleFlag(item.key, e.target.checked)}
                  />
                  <div>
                    <div className="font-medium flex items-center gap-1.5">
                      <span>{item.label}</span>
                      <span
                        className={`text-[10px] px-1.5 py-0.2 rounded font-mono ${
                          checked
                            ? "bg-emerald-100 text-emerald-700"
                            : "bg-gray-200 text-gray-600"
                        }`}
                      >
                        {checked ? "ON" : "OFF"}
                      </span>
                    </div>
                    <div className="text-xs text-gray-500 mt-0.5">{item.description}</div>
                  </div>
                </label>
              );
            })}
          </div>
        ) : (
          <div className="text-sm text-gray-400">Loading switches…</div>
        )}
      </div>

      <RoutesEditor />
      <ModelMapEditor />
    </div>
  );
}
