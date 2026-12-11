import { useEffect, useRef, useState } from "react";
import type { StatsGroupBy, StatsRow } from "../types";
import { stats as statsApi } from "../api";
import { formatCacheSummary, formatCompactTokens, formatUsdMicros } from "../observability";
import { createRequestGate } from "../requestGuard";
import { useToast } from "../components/Toast";

const RANGES: { label: string; days: number }[] = [
  { label: "24h", days: 1 },
  { label: "7d", days: 7 },
  { label: "30d", days: 30 },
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

  return (
    <div>
      <div className="flex items-center gap-4 mb-4">
        <h2 className="text-lg font-semibold">Stats</h2>
        <div className="flex gap-1">
          {RANGES.map((r) => (
            <button
              key={r.label}
              onClick={() => setDays(r.days)}
              className={`px-2.5 py-1 text-sm rounded ${
                days === r.days ? "bg-gray-900 text-white" : "bg-white border"
              }`}
            >
              {r.label}
            </button>
          ))}
        </div>
        <div className="flex gap-1">
          {(["Provider", "Model", "Session"] as const).map((g) => (
            <button
              key={g}
              onClick={() => setBy(g)}
              className={`px-2.5 py-1 text-sm rounded ${
                by === g ? "bg-gray-900 text-white" : "bg-white border"
              }`}
            >
              {g}
            </button>
          ))}
        </div>
      </div>

      {loading ? (
        <div className="text-gray-400 text-sm">Loading…</div>
      ) : rows.length === 0 ? (
        <div className="text-gray-400 text-sm">No requests in this period</div>
      ) : (
        <>
          <table className="w-full text-sm">
            <thead className="text-left text-gray-400 border-b">
              <tr>
                <th className="py-2 pr-3">group</th>
                <th className="py-2 pr-3 text-right">requests</th>
                <th className="py-2 pr-3 text-right">prompt</th>
                <th className="py-2 pr-3 text-right">completion</th>
                <th className="py-2 pr-3 text-right">cache</th>
                <th className="py-2 pr-3 text-right">est. cost</th>
                <th className="py-2 pr-3 text-right">errors</th>
                <th className="py-2 pr-3 text-right">avg_ms</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.group} className="border-b last:border-0">
                  <td className="py-2 pr-3 font-mono">{r.group}</td>
                  <td className="py-2 pr-3 text-right">{r.requests}</td>
                  <td className="py-2 pr-3 text-right" title={String(r.prompt_tokens)}>
                    {formatCompactTokens(r.prompt_tokens)}
                  </td>
                  <td className="py-2 pr-3 text-right" title={String(r.completion_tokens)}>
                    {formatCompactTokens(r.completion_tokens)}
                  </td>
                  <td className="py-2 pr-3 text-right text-xs text-emerald-700">
                    {formatCacheSummary(
                      r.prompt_tokens,
                      r.cached_prompt_tokens,
                      r.cache_write_tokens
                    )}
                  </td>
                  <td className="py-2 pr-3 text-right font-mono text-xs text-amber-700">
                    {formatUsdMicros(r.cost_usd_micros)}
                  </td>
                  <td className="py-2 pr-3 text-right text-red-600">{r.errors}</td>
                  <td className="py-2 pr-3 text-right">{r.avg_duration_ms}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <p className="mt-2 text-xs text-gray-400">
            Estimated cost uses local model pricing tables (cached token accounting aligned in v0.18.4+).
          </p>
        </>
      )}

    </div>
  );
}
