import { describe, expect, it } from "vitest";
import {
  circuitBadge,
  filterRequestLogs,
  formatCacheSummary,
  formatCompactTokens,
  formatUsdMicros,
  routeMatchSummary,
} from "./observability";
import type { RequestLog } from "./types";

describe("observability helpers", () => {
  it("formats USD micros as estimated dollar amount", () => {
    expect(formatUsdMicros(undefined)).toBe("—");
    expect(formatUsdMicros(0)).toBe("$0.0000");
    expect(formatUsdMicros(35_000)).toBe("$0.0350");
    expect(formatUsdMicros(1_250_000)).toBe("$1.2500");
  });

  it("formats compact token counts and cache hit percentage", () => {
    expect(formatCompactTokens(850)).toBe("850");
    expect(formatCompactTokens(8_000)).toBe("8.0k");
    expect(formatCompactTokens(1_500_000)).toBe("1.50M");
    expect(formatCacheSummary(2_000, 0, 0)).toBe("—");
    expect(formatCacheSummary(2_000, 8_000, 500)).toBe("8.0k (80.0%) · +500w");
  });

  it("derives three-state circuit badge from CircuitDto", () => {
    expect(
      circuitBadge({
        provider_id: "p1",
        fails: 5,
        cooldown_remaining_secs: 12,
        state: "Open",
      })
    ).toEqual({ label: "Open", tone: "red" });

    expect(
      circuitBadge({
        provider_id: "p1",
        fails: 5,
        cooldown_remaining_secs: 0,
        state: "HalfOpen",
      })
    ).toEqual({ label: "HalfOpen", tone: "amber" });

    expect(
      circuitBadge({
        provider_id: "p1",
        fails: 0,
        cooldown_remaining_secs: null,
        state: "Closed",
      })
    ).toEqual({ label: "Closed", tone: "green" });

    expect(
      circuitBadge({
        provider_id: "p1",
        fails: 5,
        cooldown_remaining_secs: 8,
      })
    ).toEqual({ label: "Open", tone: "red" });
  });

  it("summarizes route match tier, layer, and unmatched status", () => {
    const base: RequestLog = {
      ts: "2026-12-11T00:00:00Z",
      endpoint: "/v1/messages",
      model: "claude-sonnet-4",
      provider_id: "devops",
      tool: "claude",
      status: 200,
      prompt_tokens: 100,
      completion_tokens: 50,
      duration_ms: 300,
      error: null,
    };
    expect(routeMatchSummary(base)).toEqual({ label: "—", isUnmatched: false });
    expect(
      routeMatchSummary({
        ...base,
        route_match_status: "unmatched",
      })
    ).toEqual({ label: "unmatched", isUnmatched: true });
    expect(
      routeMatchSummary({
        ...base,
        route_match_status: "matched",
        matched_tier: "balanced",
        match_layer: "tier_matrix",
      })
    ).toEqual({ label: "balanced · tier_matrix", isUnmatched: false });
  });

  it("filters request logs by search query, tool, and status mode", () => {
    const logs: RequestLog[] = [
      {
        ts: "2026-12-11T00:00:01Z",
        endpoint: "/v1/messages",
        model: "claude-sonnet-4",
        provider_id: "devops",
        tool: "claude",
        status: 200,
        prompt_tokens: 100,
        completion_tokens: 50,
        duration_ms: 210,
        error: null,
        session_id: "sess-abc-123",
      },
      {
        ts: "2026-12-11T00:00:02Z",
        endpoint: "/v1/chat/completions",
        model: "weird-model",
        provider_id: "office",
        tool: "codex",
        status: 429,
        prompt_tokens: 40,
        completion_tokens: 0,
        duration_ms: 85,
        error: "rate limited",
        route_match_status: "unmatched",
      },
    ];

    expect(filterRequestLogs(logs, { query: "", tool: "all", filter: "all" })).toHaveLength(2);
    expect(filterRequestLogs(logs, { query: "sess-abc", tool: "all", filter: "all" })).toHaveLength(1);
    expect(filterRequestLogs(logs, { query: "", tool: "codex", filter: "all" })).toHaveLength(1);
    expect(filterRequestLogs(logs, { query: "", tool: "all", filter: "errors" })).toHaveLength(1);
    expect(filterRequestLogs(logs, { query: "", tool: "all", filter: "unmatched" })).toHaveLength(1);
  });
});
