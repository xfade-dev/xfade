import { useCallback, useEffect, useRef, useState } from "react";
import type { ExplainResult } from "../types";
import { explainRoute } from "../api";
import { defaultExplainQuery } from "../modelMapHelpers";
import { createRequestGate } from "../requestGuard";
import { useToast } from "./Toast";
import { Badge } from "./ui";

export interface ExplainRouteBarProps {
  tool: string;
  refreshKey: number;
  defaultQuery?: string;
  savedNote?: string;
  className?: string;
}

export function ExplainResultPanel({ result }: { result: ExplainResult }) {
  const trace = result.resolved?.trace ?? [];
  return (
    <div className="console-well p-3 text-xs space-y-1.5">
      <div className="flex flex-wrap items-center gap-2 text-[var(--ink-secondary)]">
        <Badge tone="accent">{result.mode}</Badge>
        {result.resolved && (
          <>
            <span>
              Canonical:{" "}
              <code className="font-mono text-[var(--ink-primary)]">
                {result.resolved.normalized.canonical}
              </code>
            </span>
            <span>
              Layer:{" "}
              <strong className="text-[var(--ink-primary)]">
                {result.resolved.matched_layer.kind}
              </strong>
            </span>
          </>
        )}
      </div>
      {result.entries.length > 0 ? (
        <div className="font-mono text-[var(--ink-primary)]">
          {result.entries
            .map(
              (e, i) =>
                `${i + 1}. ${e.route_id}/${e.model_override ?? "passthrough"}`
            )
            .join("  >  ")}
        </div>
      ) : (
        <div className="text-amber-700 dark:text-amber-300">
          No candidates matched (passthrough)
        </div>
      )}
      {result.excluded.length > 0 && (
        <div className="text-amber-700 dark:text-amber-300 font-mono">
          Excluded:{" "}
          {result.excluded
            .map((ex) => `${ex.provider_id} (${ex.reason})`)
            .join(", ")}
        </div>
      )}
      {trace.length > 0 && (
        <details className="pt-1 border-t border-[var(--border)]/60">
          <summary className="cursor-pointer select-none text-[var(--ink-muted)] hover:text-[var(--ink-primary)]">
            Trace ({trace.length})
          </summary>
          <ul className="mt-1.5 space-y-0.5 font-mono text-[11px] text-[var(--ink-secondary)]">
            {trace.map((step, i) => (
              <li key={`${step.stage}:${i}`} className="break-all">
                <span className="text-[var(--ink-muted)]">[{step.stage}]</span>{" "}
                {step.detail}
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

export default function ExplainRouteBar({
  tool,
  refreshKey,
  defaultQuery,
  savedNote,
  className = "",
}: ExplainRouteBarProps) {
  const { showToast } = useToast();
  const [query, setQuery] = useState(() => defaultQuery ?? defaultExplainQuery(tool));
  const [result, setResult] = useState<ExplainResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const reqGate = useRef(createRequestGate());
  const prevToolRef = useRef(tool);
  const prevDefaultQueryRef = useRef(defaultQuery);

  const runExplain = useCallback(
    async (targetTool: string, rawModel: string, notifyOnError: boolean) => {
      const trimmed = rawModel.trim();
      if (!trimmed) {
        reqGate.current.next();
        setLoading(false);
        setResult(null);
        setError(null);
        return;
      }
      const seq = reqGate.current.next();
      setLoading(true);
      setError(null);
      try {
        const res = await explainRoute(targetTool, trimmed);
        if (reqGate.current.isCurrent(seq)) {
          setResult(res);
          setError(null);
        }
      } catch (e) {
        if (reqGate.current.isCurrent(seq)) {
          const msg = String(e);
          setResult(null);
          setError(msg);
          if (notifyOnError) {
            showToast(msg, "error");
          }
        }
      } finally {
        if (reqGate.current.isCurrent(seq)) {
          setLoading(false);
        }
      }
    },
    [showToast]
  );

  useEffect(() => {
    const gate = reqGate.current;
    return () => {
      gate.next();
    };
  }, []);

  useEffect(() => {
    if (prevToolRef.current !== tool || prevDefaultQueryRef.current !== defaultQuery) {
      prevToolRef.current = tool;
      prevDefaultQueryRef.current = defaultQuery;
      const nextDefault = defaultQuery ?? defaultExplainQuery(tool);
      setQuery(nextDefault);
      setResult(null);
      setError(null);
      void runExplain(tool, nextDefault, false);
      return;
    }
    void runExplain(tool, query, false);
    // Intentionally re-runs on tool, defaultQuery, or refreshKey change (not every keystroke).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tool, refreshKey, defaultQuery]);

  return (
    <div className={`console-panel p-4 space-y-2.5 ${className}`.trim()}>
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-xs font-medium text-[var(--ink-secondary)] shrink-0">
          Explain route
        </span>
        <input
          className="console-input flex-1 min-w-[180px] text-xs font-mono"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Enter") void runExplain(tool, query, true);
          }}
          placeholder={defaultQuery ?? defaultExplainQuery(tool)}
        />
        <button
          type="button"
          className="btn-secondary py-1.5 px-3 text-xs"
          disabled={loading}
          onClick={() => void runExplain(tool, query, true)}
        >
          {loading ? "Testing…" : "Test"}
        </button>
        {savedNote && (
          <span className="text-[11px] text-[var(--ink-muted)] shrink-0">
            {savedNote}
          </span>
        )}
      </div>
      {error && (
        <div
          role="alert"
          className="rounded-lg border border-red-500/35 bg-red-500/10 px-3 py-2 text-xs text-red-700 dark:text-red-300 font-mono"
        >
          Explain failed: {error}
        </div>
      )}
      {result && <ExplainResultPanel result={result} />}
    </div>
  );
}
