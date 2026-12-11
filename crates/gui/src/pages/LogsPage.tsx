import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RequestLog } from "../types";
import { recentLogs } from "../api";
import {
  filterRequestLogs,
  formatCacheSummary,
  formatCompactTokens,
  formatUsdMicros,
  routeMatchSummary,
  type LogFilterMode,
} from "../observability";
import { createRequestGate } from "../requestGuard";
import { useToast } from "../components/Toast";

export default function LogsPage() {
  const { showToast } = useToast();
  const [rows, setRows] = useState<RequestLog[]>([]);
  const [loading, setLoading] = useState(false);
  const [query, setQuery] = useState("");
  const [toolFilter, setToolFilter] = useState("all");
  const [filterMode, setFilterMode] = useState<LogFilterMode>("all");
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const gateRef = useRef(createRequestGate());

  const refresh = useCallback(() => {
    const seq = gateRef.current.next();
    setLoading(true);
    recentLogs(200)
      .then((res) => {
        if (gateRef.current.isCurrent(seq)) setRows(res);
      })
      .catch((e) => {
        if (gateRef.current.isCurrent(seq)) showToast(String(e), "error");
      })
      .finally(() => {
        if (gateRef.current.isCurrent(seq)) setLoading(false);
      });
  }, [showToast]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  useEffect(() => {
    if (!autoRefresh) return;
    const t = setInterval(() => {
      if (!document.hidden) refresh();
    }, 5000);
    return () => clearInterval(t);
  }, [autoRefresh, refresh]);

  const tools = useMemo(
    () => Array.from(new Set(rows.map((r) => r.tool).filter(Boolean))).sort(),
    [rows]
  );

  const filtered = useMemo(
    () => filterRequestLogs(rows, { query, tool: toolFilter, filter: filterMode }),
    [rows, query, toolFilter, filterMode]
  );

  return (
    <div>
      <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
        <h2 className="text-lg font-semibold">
          Request logs{" "}
          <span className="text-sm font-normal text-gray-400">
            ({filtered.length}/{rows.length})
          </span>
        </h2>
        <div className="flex items-center gap-2">
          <label className="flex items-center gap-1.5 text-xs text-gray-600">
            <input
              type="checkbox"
              checked={autoRefresh}
              onChange={(e) => setAutoRefresh(e.target.checked)}
            />
            <span>Auto (5s)</span>
          </label>
          <button
            className="px-3 py-1.5 text-sm rounded border bg-white disabled:opacity-40"
            onClick={refresh}
            disabled={loading}
          >
            {loading ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2 mb-4">
        <input
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search model, provider, session, endpoint, error…"
          className="border rounded px-2.5 py-1.5 text-sm flex-1 min-w-[220px] bg-white"
        />
        <select
          aria-label="Filter by tool"
          className="border rounded px-2 py-1.5 text-sm bg-white"
          value={toolFilter}
          onChange={(e) => setToolFilter(e.target.value)}
        >
          <option value="all">All tools</option>
          {tools.map((t) => (
            <option key={t} value={t}>
              {t}
            </option>
          ))}
        </select>
        <div className="flex gap-1">
          {(
            [
              { key: "all", label: "All" },
              { key: "errors", label: "Errors" },
              { key: "unmatched", label: "Unmatched" },
            ] as const
          ).map((f) => (
            <button
              key={f.key}
              type="button"
              onClick={() => setFilterMode(f.key)}
              className={`px-2.5 py-1 text-sm rounded ${
                filterMode === f.key ? "bg-gray-900 text-white" : "bg-white border"
              }`}
            >
              {f.label}
            </button>
          ))}
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="text-gray-400 text-sm">
          {rows.length === 0 ? "No logs" : "No matching logs"}
        </div>
      ) : (
        <table className="w-full text-sm">
          <thead className="text-left text-gray-400 border-b">
            <tr>
              <th className="py-2 pr-2">Time</th>
              <th className="py-2 pr-2">tool</th>
              <th className="py-2 pr-2">endpoint</th>
              <th className="py-2 pr-2">model</th>
              <th className="py-2 pr-2">provider</th>
              <th className="py-2 pr-2">route</th>
              <th className="py-2 pr-2">session</th>
              <th className="py-2 pr-2 text-right">status</th>
              <th className="py-2 pr-2 text-right">tokens</th>
              <th className="py-2 pr-2 text-right">cost</th>
              <th className="py-2 pr-2 text-right">ms</th>
              <th className="py-2 pr-2">error</th>
            </tr>
          </thead>
          <tbody>
            {filtered.map((r, i) => {
              const rowKey = `${r.ts}-${r.endpoint}-${r.provider_id}-${i}`;
              const err = r.status >= 400;
              const route = routeMatchSummary(r);
              const cacheLabel = formatCacheSummary(
                r.prompt_tokens,
                r.cached_prompt_tokens,
                r.cache_write_tokens
              );
              const isExpanded = expandedKey === rowKey;
              return (
                <Fragment key={rowKey}>
                  <tr
                    onClick={() => setExpandedKey(isExpanded ? null : rowKey)}
                    className={`border-b last:border-0 cursor-pointer hover:bg-gray-50 ${
                      err ? "bg-red-50 hover:bg-red-100/60" : ""
                    }`}
                  >
                    <td className="py-1.5 pr-2 font-mono text-xs">{r.ts}</td>
                    <td className="py-1.5 pr-2 font-mono text-xs">{r.tool || "—"}</td>
                    <td className="py-1.5 pr-2 font-mono text-xs">{r.endpoint}</td>
                    <td className="py-1.5 pr-2 text-xs">{r.model ?? "—"}</td>
                    <td className="py-1.5 pr-2 font-mono text-xs">{r.provider_id}</td>
                    <td className="py-1.5 pr-2 text-xs">
                      {route.isUnmatched ? (
                        <span className="px-1.5 py-0.5 rounded bg-amber-100 text-amber-800 font-medium">
                          {route.label}
                        </span>
                      ) : (
                        <span className="text-gray-600">{route.label}</span>
                      )}
                    </td>
                    <td
                      className="py-1.5 pr-2 font-mono text-xs text-gray-500"
                      title={r.session_id ?? undefined}
                    >
                      {r.session_id ? r.session_id.slice(0, 8) : "—"}
                    </td>
                    <td className={`py-1.5 pr-2 text-right ${err ? "text-red-600" : ""}`}>
                      {r.status}
                    </td>
                    <td
                      className="py-1.5 pr-2 text-right text-xs"
                      title={
                        cacheLabel !== "—"
                          ? `prompt ${r.prompt_tokens} + completion ${r.completion_tokens} · cache ${cacheLabel}`
                          : `prompt ${r.prompt_tokens} + completion ${r.completion_tokens}`
                      }
                    >
                      {formatCompactTokens(r.prompt_tokens + r.completion_tokens)}
                    </td>
                    <td className="py-1.5 pr-2 text-right font-mono text-xs text-amber-700">
                      {formatUsdMicros(r.cost_usd_micros)}
                    </td>
                    <td className="py-1.5 pr-2 text-right text-xs">{r.duration_ms}</td>
                    <td className="py-1.5 pr-2 text-xs text-red-600 max-w-[200px] truncate">
                      {r.error ?? ""}
                    </td>
                  </tr>
                  {isExpanded && (
                    <tr className="bg-gray-50 border-b">
                      <td colSpan={12} className="p-3 text-xs space-y-1.5">
                        <div className="grid grid-cols-2 md:grid-cols-4 gap-2 font-mono">
                          <div>
                            <span className="text-gray-400">session:</span>{" "}
                            {r.session_id ?? "—"}
                          </div>
                          <div>
                            <span className="text-gray-400">match_status:</span>{" "}
                            {r.route_match_status ?? "—"}
                          </div>
                          <div>
                            <span className="text-gray-400">tier/layer:</span>{" "}
                            {[r.matched_tier, r.match_layer].filter(Boolean).join(" / ") || "—"}
                          </div>
                          <div>
                            <span className="text-gray-400">cost:</span>{" "}
                            {formatUsdMicros(r.cost_usd_micros)}
                          </div>
                          <div>
                            <span className="text-gray-400">prompt:</span> {r.prompt_tokens}
                          </div>
                          <div>
                            <span className="text-gray-400">completion:</span>{" "}
                            {r.completion_tokens}
                          </div>
                          <div>
                            <span className="text-gray-400">cache_read:</span>{" "}
                            {r.cached_prompt_tokens ?? 0}
                          </div>
                          <div>
                            <span className="text-gray-400">cache_write:</span>{" "}
                            {r.cache_write_tokens ?? 0}
                          </div>
                        </div>
                        {r.error && (
                          <div className="text-red-700 font-mono bg-red-50 border border-red-200 rounded p-2 whitespace-pre-wrap break-all">
                            {r.error}
                          </div>
                        )}
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
          </tbody>
        </table>
      )}
    </div>
  );
}
