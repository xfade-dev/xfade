import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ExplainResult } from "../types";
import ExplainRouteBar, { ExplainResultPanel } from "./ExplainRouteBar";
import { ToastProvider } from "./Toast";

const MOCK_EXPLAIN: ExplainResult = {
  mode: "matrix_authoritative",
  entries: [
    {
      route_id: "relay-a",
      tool: "claude",
      model_override: "claude-sonnet-4-5",
      tier: "balanced",
    },
  ],
  excluded: [{ provider_id: "openai-b", reason: "circuit_open" }],
  resolved: {
    tool: "claude",
    normalized: {
      raw: "claude-sonnet-5-5[1m]",
      canonical: "claude-sonnet-5-5",
      min_context: 1000000,
      inferred_tier: "balanced",
    },
    matched_layer: { kind: "tier", tier: "balanced", fallback_global_tool: false },
    candidates: [],
    sticky_locked: false,
    trace: [
      { stage: "normalize", detail: "canonical=claude-sonnet-5-5" },
      { stage: "tier_lookup", detail: "matched balanced cell relay-a" },
    ],
  },
};

describe("ExplainRouteBar", () => {
  it("renders Explain route input, Test button, and optional savedNote", () => {
    const html = renderToStaticMarkup(
      <ToastProvider>
        <ExplainRouteBar tool="*" refreshKey={0} savedNote="reflects saved config" />
      </ToastProvider>
    );
    expect(html).toContain("Explain route");
    expect(html).toContain("Test");
    expect(html).toContain("reflects saved config");
    expect(html).toContain('value="claude-sonnet-5-5[1m]"');
  });

  it("renders entries, excluded reasons, and collapsible Trace details", () => {
    const html = renderToStaticMarkup(<ExplainResultPanel result={MOCK_EXPLAIN} />);
    expect(html).toContain("relay-a/claude-sonnet-4-5");
    expect(html).toContain("openai-b (circuit_open)");
    expect(html).toContain("<details");
    expect(html).not.toContain("<details open");
    expect(html).toContain("Trace (2)");
    expect(html).toContain("matched balanced cell relay-a");
  });
});
