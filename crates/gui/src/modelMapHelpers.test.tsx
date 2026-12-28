import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ModelCandidateDto } from "./types";
import {
  buildUnmatchedFixPlan,
  defaultExplainQuery,
  filterModelCandidates,
  formatCandidateMeta,
  inferUnmatchedTierHint,
} from "./modelMapHelpers";
import ModelCombobox from "./components/ModelCombobox";

const SAMPLE: ModelCandidateDto[] = [
  { id: "gpt-4.1", source: "catalog", context_window: 128000 },
  { id: "claude-sonnet-4-5", source: "history", context_window: null },
  { id: "my-sonnet-proxy", source: "configured", context_window: null },
  { id: "snt-fast", source: "catalog", context_window: 200000 },
];

describe("modelMapHelpers", () => {
  it("filterModelCandidates preserves order when query is empty", () => {
    expect(filterModelCandidates(SAMPLE, "   ").map((c) => c.id)).toEqual(
      SAMPLE.map((c) => c.id)
    );
  });

  it("filterModelCandidates ranks prefix before substring before subsequence", () => {
    const res = filterModelCandidates(
      [
        { id: "s-x-n-t", source: "catalog", context_window: null },
        { id: "my-snt-model", source: "catalog", context_window: null },
        { id: "SNT-primary", source: "catalog", context_window: null },
        { id: "unrelated", source: "catalog", context_window: null },
      ],
      "snt"
    );
    expect(res.map((c) => c.id)).toEqual([
      "SNT-primary",
      "my-snt-model",
      "s-x-n-t",
    ]);
  });

  it("defaultExplainQuery picks tool-appropriate model names", () => {
    expect(defaultExplainQuery("claude")).toBe("claude-sonnet-5-5[1m]");
    expect(defaultExplainQuery("claude-code")).toBe("claude-sonnet-5-5[1m]");
    expect(defaultExplainQuery("codex")).toBe("gpt-5.2-codex");
    expect(defaultExplainQuery("opencode")).toBe("claude-sonnet-5-5[1m]");
  });

  it("inferUnmatchedTierHint matches Claude and non-Claude families with optional tool scope", () => {
    expect(inferUnmatchedTierHint("claude-opus-4-6")).toBe("flagship");
    expect(inferUnmatchedTierHint("claude-sonnet-5-5[1m]")).toBe("balanced");
    expect(inferUnmatchedTierHint("claude-haiku-4-5")).toBe("fast");
    expect(inferUnmatchedTierHint("gpt-5.2-codex", "codex")).toBe("balanced");
    expect(inferUnmatchedTierHint("gpt-5-mini", "codex")).toBe("fast");
    expect(inferUnmatchedTierHint("gpt-5-nano", "codex")).toBe("aux");
    expect(inferUnmatchedTierHint("o3-pro", "codex")).toBe("flagship");
    expect(inferUnmatchedTierHint("google/gemini-2.5-pro", "agy")).toBe("flagship");
    expect(inferUnmatchedTierHint("gemini-2.5-flash-lite", "agy")).toBe("aux");
    expect(inferUnmatchedTierHint("deepseek-reasoner")).toBe("flagship");
    expect(inferUnmatchedTierHint("qwen-coder")).toBe("balanced");
    expect(inferUnmatchedTierHint("glm-4-flash")).toBe("fast");
    expect(inferUnmatchedTierHint("gpt-5.2-codex", "claude")).toBeNull();
    expect(inferUnmatchedTierHint("weird-model-x")).toBeNull();
  });

  it("formatCandidateMeta includes context window and human-readable source", () => {
    expect(formatCandidateMeta({ id: "a", source: "catalog", context_window: 200000 })).toBe(
      "200k ctx · catalog"
    );
    expect(formatCandidateMeta({ id: "b", source: "history", context_window: null })).toBe(
      "2xx history"
    );
    expect(formatCandidateMeta({ id: "c", source: "configured", context_window: 512 })).toBe(
      "512 ctx · configured"
    );
  });

  it("buildUnmatchedFixPlan produces tier upsert or exact override fallback", () => {
    const tierPlan = buildUnmatchedFixPlan({
      tool: "claude",
      clientModel: "claude-sonnet-5-5[1m]",
      providerId: "relay-a",
      upstreamModel: "claude-sonnet-4-5",
      asOverride: false,
      tier: "balanced",
    });
    expect(tierPlan.scope).toEqual({ kind: "partial_upsert" });
    expect(tierPlan.cell_ops).toEqual([
      {
        op: "upsert",
        tier: "balanced",
        provider_id: "relay-a",
        upstream_model: "claude-sonnet-4-5",
        priority: null,
        weight: null,
      },
    ]);
    expect(tierPlan.override_ops).toEqual([]);

    const ovrPlan = buildUnmatchedFixPlan({
      tool: "claude",
      clientModel: "weird-model-x",
      providerId: "relay-a",
      upstreamModel: "gpt-4.1",
      asOverride: false,
      tier: null,
    });
    expect(ovrPlan.cell_ops).toEqual([]);
    expect(ovrPlan.override_ops).toEqual([
      {
        op: "upsert",
        client_model: "weird-model-x",
        provider_id: "relay-a",
        upstream_model: "gpt-4.1",
        priority: null,
      },
    ]);
  });
});

describe("ModelCombobox", () => {
  it("renders a combobox input with current value", () => {
    const html = renderToStaticMarkup(
      <ModelCombobox value="glm-4" onChange={() => {}} ariaLabel="Upstream model" />
    );
    expect(html).toContain('role="combobox"');
    expect(html).toContain('value="glm-4"');
    expect(html).toContain('aria-label="Upstream model"');
  });
});
