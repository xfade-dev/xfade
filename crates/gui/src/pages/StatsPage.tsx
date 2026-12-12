import { useEffect, useMemo, useRef, useState } from "react";
import type { StatsGroupBy, StatsRow } from "../types";
import { stats as statsApi } from "../api";
import {
  formatCacheSummary,
  formatCompactTokens,
  formatUsdMicros,
} from "../observability";
import { createRequestGate } from "../requestGuard";
import { useToast } from "../components/Toast";
import { Badge, SegmentedControl } from "../components/ui";

const RANGES: { label: string; value: number }[] = [
  { label: "24h", value: 1 },
  { label: "7d", value: 7 },
  { label: "30d", value: 30 },
];

function sinceTs(days: number): string {
  return new Date(Date.now() - days * 86400000).toISOString();
}

export default function StatsPage() {
  const { showToast } = useToast();
  const [days, setDays] = useState(7);
  const [by, setBy] = useState<StatsGroupBy>("Provider");
  const [rows, setRows] = useState<StatsRow[]>([]);
  const [loading, setLoading] = useState(false);
  const gateRef = useRef(createRequestGate());

  useEffect(() => {
    const seq = gateRef.current.next();
    setLoading(true);
    statsApi(sinceTs(days), by)
      .then((res) => {
        if (gateRef.current.isCurrent(seq)) setRows(res);
      })
      .catch((e) => {
        if (gateRef.current.isCurrent(seq)) showToast(String(e), "error");
      })
      .finally(() => {
        if (gateRef.current.isCurrent(seq)) setLoading(false);
      });
  }, [days, by, showToast]);

  const totals = useMemo(() => {
    let requests = 0;
    let prompt = 0;
    let completion = 0;
    let cached = 0;
    let cacheWrite = 0;
    let costMicros = 0;
    let errors = 0;
    let weightedLatency = 0;
    let maxRequests = 0;

    for (const r of rows) {
      requests += r.requests;
      prompt += r.prompt_tokens;
      completion += r.completion_tokens;
      cached += r.cached_prompt_tokens ?? 0;
      cacheWrite += r.cache_write_tokens ?? 0;
      costMicros += r.cost_usd_micros ?? 0;
      errors += r.errors;
      weightedLatency += r.avg_duration_ms * r.requests;
      if (r.requests > maxRequests) maxRequests = r.requests;
    }
    const avgLatency = requests > 0 ? Math.round(weightedLatency / requests) : 0;
    const errorRate = requests > 0 ? (errors / requests) * 100 : 0;
    const cacheDenominator = prompt + cached;
    const cacheRate =
      cacheDenominator > 0 && cached > 0 ? (cached / cacheDenominator) * 100 : null;
    return {
      requests,
      prompt,
      completion,
      cached,
      cacheWrite,
      cacheRate,
      costMicros,
      errors,
      avgLatency,
      errorRate,
      maxRequests,
    };
  }, [rows]);

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
            Usage & stats
          </h1>
          <p className="text-[13px] text-[var(--ink-muted)] mt-0.5">
            Aggregated proxy traffic, cache utilization, estimated cost, and upstream latency.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <SegmentedControl
            value={days}
            onChange={setDays}
            options={RANGES}
          />
          <SegmentedControl
            value={by}
            onChange={setBy}
            options={[
              { value: "Provider" as const, label: "Provider" },
              { value: "Model" as const, label: "Model" },
              { value: "Session" as const, label: "Session" },
            ]}
          />
        </div>
      </div>

      {/* KPI Summary Strip */}
      <div className="grid grid-cols-2 lg:grid-cols-5 gap-3">
        <div className="console-panel p-3.5">
          <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
            Requests
          </div>
          <div className="text-xl font-semibold font-mono tabular-nums text-[var(--ink-primary)] mt-1">
            {totals.requests.toLocaleString()}
          </div>
          <div className="text-[11px] text-[var(--ink-muted)] mt-1 tabular-nums">
            {totals.errors > 0 ? (
              <span className="text-red-600 dark:text-red-400">
                {totals.errors} errors ({totals.errorRate.toFixed(1)}%)
              </span>
            ) : (
              "0 errors"
            )}
          </div>
        </div>

        <div className="console-panel p-3.5">
          <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
            Total tokens
          </div>
          <div className="text-xl font-semibold font-mono tabular-nums text-[var(--ink-primary)] mt-1">
            {formatCompactTokens(totals.prompt + totals.completion)}
          </div>
          <div className="text-[11px] text-[var(--ink-muted)] mt-1 font-mono tabular-nums">
            {formatCompactTokens(totals.prompt)} in · {formatCompactTokens(totals.completion)} out
          </div>
        </div>

        <div className="console-panel p-3.5">
          <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
            Cache hit
          </div>
          <div className="text-xl font-semibold font-mono tabular-nums text-emerald-600 dark:text-emerald-400 mt-1">
            {totals.cacheRate != null ? `${totals.cacheRate.toFixed(1)}%` : "—"}
          </div>
          <div className="text-[11px] text-[var(--ink-muted)] mt-1 font-mono tabular-nums">
            {formatCompactTokens(totals.cached)} read
            {totals.cacheWrite > 0 ? ` · +${formatCompactTokens(totals.cacheWrite)}w` : ""}
          </div>
        </div>

        <div className="console-panel p-3.5">
          <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
            Est. spend
          </div>
          <div className="text-xl font-semibold font-mono tabular-nums text-amber-700 dark:text-amber-300 mt-1">
            {formatUsdMicros(totals.costMicros)}
          </div>
          <div className="text-[11px] text-[var(--ink-muted)] mt-1">
            Local pricing table
          </div>
        </div>

        <div className="console-panel p-3.5 col-span-2 lg:col-span-1">
          <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)]">
            Avg latency
          </div>
          <div className="text-xl font-semibold font-mono tabular-nums text-[var(--ink-primary)] mt-1">
            {totals.requests > 0 ? `${totals.avgLatency}ms` : "—"}
          </div>
          <div className="text-[11px] text-[var(--ink-muted)] mt-1">
            Weighted across groups
          </div>
        </div>
      </div>

      {/* Breakdown Table */}
      <div className="console-panel overflow-hidden">
        {loading ? (
          <div className="p-10 text-center text-sm text-[var(--ink-muted)]">
            Loading telemetry…
          </div>
        ) : rows.length === 0 ? (
          <div className="p-10 text-center text-sm text-[var(--ink-muted)]">
            No requests recorded in the last {days}d.
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-[13px] border-collapse">
              <thead>
                <tr className="bg-[var(--bg-subtle)]/60 border-b border-[var(--border)] text-left text-xs font-medium text-[var(--ink-muted)]">
                  <th className="py-2.5 pl-4 pr-3">{by}</th>
                  <th className="py-2.5 pr-3 text-right w-40">Requests</th>
                  <th className="py-2.5 pr-3 text-right">Prompt</th>
                  <th className="py-2.5 pr-3 text-right">Completion</th>
                  <th className="py-2.5 pr-3 text-right">Cache</th>
                  <th className="py-2.5 pr-3 text-right">Est. cost</th>
                  <th className="py-2.5 pr-3 text-right">Errors</th>
                  <th className="py-2.5 pl-2 pr-4 text-right">Avg ms</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--border)]">
                {rows.map((r) => {
                  const pct =
                    totals.maxRequests > 0
                      ? Math.max(4, Math.round((r.requests / totals.maxRequests) * 100))
                      : 0;
                  return (
                    <tr
                      key={r.group}
                      className="hover:bg-[var(--bg-hover)]/60 transition-colors"
                    >
                      <td className="py-2.5 pl-4 pr-3 font-mono font-medium text-[var(--ink-primary)]">
                        {r.group}
                      </td>
                      <td className="py-2.5 pr-3">
                        <div className="flex items-center justify-end gap-2.5">
                          <div className="w-16 h-1.5 rounded-full bg-[var(--bg-subtle)] overflow-hidden hidden sm:block">
                            <div
                              className="h-full rounded-full bg-[var(--accent)]"
                              style={{ width: `${pct}%` }}
                            />
                          </div>
                          <span className="font-mono tabular-nums text-[var(--ink-primary)] w-12 text-right">
                            {r.requests.toLocaleString()}
                          </span>
                        </div>
                      </td>
                      <td
                        className="py-2.5 pr-3 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]"
                        title={String(r.prompt_tokens)}
                      >
                        {formatCompactTokens(r.prompt_tokens)}
                      </td>
                      <td
                        className="py-2.5 pr-3 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]"
                        title={String(r.completion_tokens)}
                      >
                        {formatCompactTokens(r.completion_tokens)}
                      </td>
                      <td className="py-2.5 pr-3 text-right font-mono tabular-nums text-xs text-emerald-600 dark:text-emerald-400">
                        {formatCacheSummary(
                          r.prompt_tokens,
                          r.cached_prompt_tokens,
                          r.cache_write_tokens
                        )}
                      </td>
                      <td className="py-2.5 pr-3 text-right font-mono tabular-nums text-xs text-amber-700 dark:text-amber-300">
                        {formatUsdMicros(r.cost_usd_micros)}
                      </td>
                      <td className="py-2.5 pr-3 text-right font-mono tabular-nums text-xs">
                        {r.errors > 0 ? (
                          <Badge tone="red" mono>
                            {r.errors}
                          </Badge>
                        ) : (
                          <span className="text-[var(--ink-muted)]">0</span>
                        )}
                      </td>
                      <td className="py-2.5 pl-2 pr-4 text-right font-mono tabular-nums text-xs text-[var(--ink-secondary)]">
                        {r.avg_duration_ms}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <p className="text-xs text-[var(--ink-muted)]">
        Estimated cost uses local model pricing tables with cached token accounting aligned in v0.18.4+.
      </p>
    </div>
  );
}
