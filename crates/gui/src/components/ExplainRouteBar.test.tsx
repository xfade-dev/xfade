import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ExplainResult } from "../types";

vi.mock("../api", () => ({
  explainRoute: vi.fn(),
}));

import { explainRoute } from "../api";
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

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("ExplainRouteBar", () => {
  let container: HTMLDivElement;
  let root: Root | null = null;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    vi.clearAllMocks();
    container = document.createElement("div");
    document.body.appendChild(container);
  });

  afterEach(async () => {
    if (root) {
      await act(async () => {
        root?.unmount();
      });
      root = null;
    }
    container.remove();
  });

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

  it("clears stale result and shows inline error when auto-refresh fails", async () => {
    const mockExplain = vi.mocked(explainRoute);
    mockExplain.mockResolvedValueOnce(MOCK_EXPLAIN);
    mockExplain.mockRejectedValueOnce(new Error("db locked"));

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ExplainRouteBar tool="claude" refreshKey={0} />
        </ToastProvider>
      );
    });
    expect(container.textContent).toContain("relay-a/claude-sonnet-4-5");

    await act(async () => {
      root?.render(
        <ToastProvider>
          <ExplainRouteBar tool="claude" refreshKey={1} />
        </ToastProvider>
      );
    });
    expect(container.textContent).not.toContain("relay-a/claude-sonnet-4-5");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "db locked"
    );
  });

  it("drops stale out-of-order responses via request gate", async () => {
    const first = deferred<ExplainResult>();
    const second = deferred<ExplainResult>();
    const mockExplain = vi.mocked(explainRoute);
    mockExplain
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ExplainRouteBar tool="claude" refreshKey={0} />
        </ToastProvider>
      );
    });
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ExplainRouteBar tool="claude" refreshKey={1} />
        </ToastProvider>
      );
    });

    const newerResult: ExplainResult = {
      ...MOCK_EXPLAIN,
      entries: [
        {
          route_id: "relay-new",
          tool: "claude",
          model_override: "claude-sonnet-5-0",
          tier: "balanced",
        },
      ],
    };

    await act(async () => {
      second.resolve(newerResult);
      await second.promise;
    });
    expect(container.textContent).toContain("relay-new/claude-sonnet-5-0");

    await act(async () => {
      first.resolve(MOCK_EXPLAIN);
      await first.promise;
    });
    expect(container.textContent).toContain("relay-new/claude-sonnet-5-0");
    expect(container.textContent).not.toContain("relay-a/claude-sonnet-4-5");
  });
});
