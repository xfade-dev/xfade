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
import {
  ChevronDownIcon,
  ChevronRightIcon,
  RefreshIcon,
  SearchIcon,
} from "../components/Icons";
import { Badge, SegmentedControl, Switch } from "../components/ui";

function shortTime(ts: string): string {
  const m = ts.match(/T(\d{2}:\d{2}:\d{2})/);
  return m ? m[1] : ts;
}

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
    <div className="space-y-4">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2.5">
            <h1 className="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
              Request logs
            </h1>
            <Badge mono tone="neutral">
              {filtered.length}/{rows.length}
            </Badge>
          </div>
          <p className="text-[13px] text-[var(--ink-muted)] mt-0.5">
            Inspect recent proxy traffic, route decisions, token accounting, and upstream errors.
          </p>
        </div>

        <div className="flex items-center gap-3">
          <label className="flex items-center gap-2 text-xs text-[var(--ink-secondary)] cursor-pointer select-none">
            <Switch
              checked={autoRefresh}
              ariaLabel="Live refresh every 5 seconds"
              onChange={setAutoRefresh}
            />
            <span>Live (5s)</span>
          </label>
          <button
            type="button"
            className="btn-secondary"
            onClick={refresh}
            disabled={loading}
          >
            <RefreshIcon size={13} className={loading ? "animate-spin" : ""} />
            <span>{loading ? "Refreshing…" : "Refresh"}</span>
          </button>
        </div>
      </div>

      {/* Filter toolbar */}
      <div className="flex flex-wrap items-center gap-2.5">
        <div className="relative flex-1 min-w-[240px]">
          <SearchIcon
            size={14}
            className="absolute left-3 top-1/2 -translate-y-1/2 text-[var(--ink-muted)] pointer-events-none"
          />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search model, provider, session, endpoint, error…"
            className="console-input w-full pl-8"
          />
        </div>

        <select
          aria-label="Filter by tool"
          className="console-input font-mono text-xs"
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

        <SegmentedControl
          value={filterMode}
          onChange={setFilterMode}
          options={[
            { value: "all" as const, label: "All" },
            { value: "errors" as const, label: "Errors" },
            { value: "unmatched" as const, label: "Unmatched" },
          ]}
        />
      </div>

      {/* Table */}
      <div className="console-panel overflow-hidden">
        {filtered.length === 0 ? (
          <div className="p-10 text-center text-sm text-[var(--ink-muted)]">
            {rows.length === 0
              ? "No request logs recorded yet."
              : "No logs match the current filter."}
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-[13px] border-collapse">
              <thead>
                <tr className="bg-[var(--bg-subtle)]/60 border-b border-[var(--border)] text-left text-xs font-medium text-[var(--ink-muted)]">
                  <th className="py-2.5 pl-3 pr-1 w-7" />
                  <th className="py-2.5 pr-3">Time</th>
                  <th className="py-2.5 pr-3">Tool</th>
                  <th className="py-2.5 pr-3">Model</th>
                  <th className="py-2.5 pr-3">Provider</th>
                  <th className="py-2.5 pr-3">Route</th>
                  <th className="py-2.5 pr-3 text-right">Status</th>
                  <th className="py-2.5 pr-3 text-right">Tokens</th>
                  <th className="py-2.5 pr-3 text-right">Cost</th>
                  <th className="py-2.5 pl-2 pr-4 text-right">Latency</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--border)]">
                {filtered.map((r, i) => {
                  const rowKey = `${r.ts}-${r.endpoint}-${r.provider_id}-${i}`;
                  const is5xx = r.status >= 500;
                  const is4xx = r.status >= 400 && r.status < 500;
                  const isErr = r.status >= 400;
                  const route = routeMatchSummary(r);
                  const cacheLabel = formatCacheSummary(
                    r.prompt_tokens,
                    r.cached_prompt_tokens,
                    r.cache_write_tokens
                  );
                  const isExpanded = expandedKey === rowKey;
                  const statusTone = is5xx ? "red" : is4xx ? "amber" : "green";

                  return (
                    <Fragment key={rowKey}>
                      <tr
                        onClick={() => setExpandedKey(isExpanded ? null : rowKey)}
                        className={`cursor-pointer transition-colors ${
                          isErr
                            ? "bg-[var(--danger-soft)]/50 hover:bg-[var(--danger-soft)]"
                            : "hover:bg-[var(--bg-hover)]/65"
                        }`}
                      >
                        <td className="py-2 pl-3 pr-1 text-[var(--ink-muted)]">
                          {isExpanded ? (
                            <ChevronDownIcon size={12} />
                          ) : (
                            <ChevronRightIcon size={12} />
                          )}
                        </td>
                        <td
                          className="py-2 pr-3 font-mono text-xs tabular-nums text-[var(--ink-secondary)] whitespace-nowrap"
                          title={r.ts}
                        >
                          {shortTime(r.ts)}
                        </td>
                        <td className="py-2 pr-3 font-mono text-xs text-[var(--ink-secondary)]">
                          {r.tool || "—"}
                        </td>
                        <td className="py-2 pr-3 font-mono text-xs text-[var(--ink-primary)] max-w-[180px] truncate">
                          {r.model ?? "—"}
                        </td>
                        <td className="py-2 pr-3 font-mono text-xs text-[var(--ink-secondary)]">
                          {r.provider_id}
                        </td>
                        <td className="py-2 pr-3 text-xs">
                          {route.isUnmatched ? (
                            <Badge tone="amber">{route.label}</Badge>
                          ) : (
                            <span className="text-[var(--ink-secondary)]">{route.label}</span>
                          )}
                        </td>
                        <td className="py-2 pr-3 text-right">
                          <Badge tone={statusTone} mono>
                            {r.status}
                          </Badge>
                        </td>
                        <td
                          className="py-2 pr-3 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]"
                          title={
                            cacheLabel !== "—"
                              ? `prompt ${r.prompt_tokens} + completion ${r.completion_tokens} · cache ${cacheLabel}`
                              : `prompt ${r.prompt_tokens} + completion ${r.completion_tokens}`
                          }
                        >
                          {formatCompactTokens(r.prompt_tokens + r.completion_tokens)}
                        </td>
                        <td className="py-2 pr-3 text-right font-mono tabular-nums text-xs text-amber-700 dark:text-amber-300">
                          {formatUsdMicros(r.cost_usd_micros)}
                        </td>
                        <td className="py-2 pl-2 pr-4 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)] whitespace-nowrap">
                          {r.duration_ms}ms
                        </td>
                      </tr>
                      {isExpanded && (
                        <tr className="bg-[var(--bg-subtle)]/75">
                          <td colSpan={10} className="p-4 text-xs space-y-2.5">
                            <div className="grid grid-cols-2 md:grid-cols-4 gap-2.5 font-mono">
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Endpoint
                                </div>
                                <div className="text-[var(--ink-primary)] truncate">
                                  {r.endpoint}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Session
                                </div>
                                <div className="text-[var(--ink-primary)] truncate">
                                  {r.session_id ?? "—"}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Match / Tier
                                </div>
                                <div className="text-[var(--ink-primary)] break-words">
                                  {[r.route_match_status, r.matched_tier, r.match_layer]
                                    .filter(Boolean)
                                    .join(" · ") || "—"}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Timestamp
                                </div>
                                <div className="text-[var(--ink-primary)] truncate">{r.ts}</div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Prompt tokens
                                </div>
                                <div className="text-[var(--ink-primary)] tabular-nums">
                                  {r.prompt_tokens.toLocaleString()}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Completion tokens
                                </div>
                                <div className="text-[var(--ink-primary)] tabular-nums">
                                  {r.completion_tokens.toLocaleString()}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Cache read
                                </div>
                                <div className="text-emerald-600 dark:text-emerald-400 tabular-nums">
                                  {(r.cached_prompt_tokens ?? 0).toLocaleString()}
                                </div>
                              </div>
                              <div className="console-well px-2.5 py-1.5">
                                <div className="text-[10px] uppercase text-[var(--ink-muted)] font-sans">
                                  Cache write
                                </div>
                                <div className="text-[var(--ink-primary)] tabular-nums">
                                  {(r.cache_write_tokens ?? 0).toLocaleString()}
                                </div>
                              </div>
                            </div>
                            {r.error && (
                              <div className="rounded-lg bg-[var(--danger-soft)] border border-red-500/30 px-3 py-2 font-mono text-red-700 dark:text-red-300 whitespace-pre-wrap break-all">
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
          </div>
        )}
      </div>
    </div>
  );
}
