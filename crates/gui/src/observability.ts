import type { CircuitDto, RequestLog } from "./types";

/** Format a token count compactly (matching the TUI's k / M notation). */
export function formatCompactTokens(tokens: number): string {
  const n = Math.max(0, tokens);
  if (n >= 1_000_000) {
    return `${(n / 1_000_000).toFixed(2)}M`;
  }
  if (n >= 1_000) {
    return `${(n / 1_000).toFixed(1)}k`;
  }
  return String(n);
}

/** Format micro-USD cost as an estimated dollar string. */
export function formatUsdMicros(micros?: number | null): string {
  if (micros == null) {
    return "—";
  }
  return `$${(micros / 1_000_000).toFixed(4)}`;
}

/** Format prompt cache read/hit and write counts. */
export function formatCacheSummary(
  promptTokens: number,
  cachedPromptTokens?: number | null,
  cacheWriteTokens?: number | null
): string {
  const read = Math.max(0, cachedPromptTokens ?? 0);
  const write = Math.max(0, cacheWriteTokens ?? 0);
  if (read === 0 && write === 0) {
    return "—";
  }
  const parts: string[] = [];
  if (read > 0) {
    const denom = Math.max(1, Math.max(0, promptTokens) + read);
    const hitPct = (100 * read) / denom;
    parts.push(`${formatCompactTokens(read)} (${hitPct.toFixed(1)}%)`);
  }
  if (write > 0) {
    parts.push(`+${formatCompactTokens(write)}w`);
  }
  return parts.join(" · ");
}

/** Map CircuitDto to a consistent three-state label and color tone. */
export function circuitBadge(circuit: CircuitDto): {
  label: "Closed" | "Open" | "HalfOpen";
  tone: "green" | "red" | "amber";
} {
  if (circuit.state === "Open") {
    return { label: "Open", tone: "red" };
  }
  if (circuit.state === "HalfOpen") {
    return { label: "HalfOpen", tone: "amber" };
  }
  if (circuit.state === "Closed") {
    return { label: "Closed", tone: "green" };
  }
  if (circuit.cooldown_remaining_secs != null && circuit.cooldown_remaining_secs > 0) {
    return { label: "Open", tone: "red" };
  }
  return { label: "Closed", tone: "green" };
}

/** Summarize route match status, tier, and layer for request logs. */
export function routeMatchSummary(log: RequestLog): {
  label: string;
  isUnmatched: boolean;
} {
  if (log.route_match_status === "unmatched") {
    return { label: "unmatched", isUnmatched: true };
  }
  const tierLayer = [log.matched_tier, log.match_layer].filter(Boolean).join(" · ");
  if (tierLayer) {
    return { label: tierLayer, isUnmatched: false };
  }
  if (log.route_match_status) {
    return { label: log.route_match_status, isUnmatched: false };
  }
  return { label: "—", isUnmatched: false };
}

export type LogFilterMode = "all" | "errors" | "unmatched";

/** Filter request logs by search query, tool name, and status mode. */
export function filterRequestLogs(
  logs: RequestLog[],
  opts: { query: string; tool: string; filter: LogFilterMode }
): RequestLog[] {
  const q = opts.query.trim().toLowerCase();
  return logs.filter((r) => {
    if (opts.tool !== "all" && r.tool !== opts.tool) {
      return false;
    }
    if (opts.filter === "errors" && r.status < 400 && !r.error) {
      return false;
    }
    if (opts.filter === "unmatched" && r.route_match_status !== "unmatched") {
      return false;
    }
    if (!q) {
      return true;
    }
    const haystack = [
      r.model ?? "",
      r.provider_id,
      r.tool,
      r.endpoint,
      r.session_id ?? "",
      r.error ?? "",
      r.matched_tier ?? "",
      r.match_layer ?? "",
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(q);
  });
}
