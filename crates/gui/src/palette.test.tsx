import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Provider, RoutingMatrixView } from "./types";

vi.mock("./api", () => ({
  getToolTabs: vi.fn(),
  listProviders: vi.fn(),
  isToolDirect: vi.fn(),
  listBackups: vi.fn(),
  proxyStatus: vi.fn(),
  getProxyFlags: vi.fn(),
  getRoutes: vi.fn(),
  getToolRoutes: vi.fn(),
  getRoutingMatrix: vi.fn(),
  listModelOverrides: vi.fn(),
  getModelMap: vi.fn(),
  listModelMapProfiles: vi.fn(),
  explainRoute: vi.fn(),
  listModelCandidates: vi.fn(),
}));

import * as api from "./api";
import Layout, { type Page } from "./components/Layout";
import ModelMapEditor from "./components/ModelMapEditor";
import RoutesEditor from "./components/RoutesEditor";
import { ConfirmProvider } from "./components/ConfirmDialog";
import { ToastProvider } from "./components/Toast";
import { Badge, SegmentedControl, StatusDot } from "./components/ui";
import ProvidersPage from "./pages/ProvidersPage";
import ProxyPage from "./pages/ProxyPage";

function relativeLuminance(hex: string): number {
  const clean = hex.trim().replace(/^#/, "");
  const [r, g, b] = [0, 2, 4].map((offset) => {
    const c = parseInt(clean.slice(offset, offset + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(hexA: string, hexB: string): number {
  const lA = relativeLuminance(hexA);
  const lB = relativeLuminance(hexB);
  return (Math.max(lA, lB) + 0.05) / (Math.min(lA, lB) + 0.05);
}

function readCssToken(cssBlock: string, name: string): string {
  const match = cssBlock.match(new RegExp(`${name}:\\s*([^;]+);`));
  if (!match) throw new Error(`Missing CSS token ${name}`);
  return match[1].trim();
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("GUI palette and state-highlight polish (Plan E)", () => {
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

  it("synchronizes the sidebar active highlight pill across all routes", () => {
    const pages: { key: Page; label: string }[] = [
      { key: "providers", label: "Providers" },
      { key: "proxy", label: "Proxy" },
      { key: "stats", label: "Stats" },
      { key: "logs", label: "Logs" },
      { key: "settings", label: "Settings" },
    ];

    for (const current of pages) {
      const html = renderToStaticMarkup(
        <Layout
          active={current.key}
          onNavigate={() => {}}
          onOpenSecurity={() => {}}
          proxyStatus={{
            running: true,
            managed: false,
            port: 24860,
            host: "127.0.0.1",
            auth_enabled: false,
            circuits: [],
          }}
          trustState="Guarded"
          onRestartProxy={() => {}}
        >
          <div>content</div>
        </Layout>
      );
      const wrap = document.createElement("div");
      wrap.innerHTML = html;
      const buttons = Array.from(wrap.querySelectorAll('nav[aria-label="Primary"] button'));
      expect(buttons).toHaveLength(pages.length);

      for (const btn of buttons) {
        const text = btn.textContent?.trim();
        const isExpected = text === current.label;
        expect(btn.getAttribute("data-active")).toBe(isExpected ? "true" : "false");
        expect(btn.getAttribute("aria-current")).toBe(isExpected ? "page" : null);
        if (isExpected) {
          expect(btn.className).toContain("bg-[var(--accent-soft)]");
          expect(btn.querySelector("span[aria-hidden='true']")).not.toBeNull();
        } else {
          expect(btn.className).not.toContain("bg-[var(--accent-soft)]");
          expect(btn.className).toContain("bg-transparent");
          expect(btn.querySelector("span[aria-hidden='true']")).toBeNull();
        }
      }
    }
  });

  it("moves the active white pill cleanly across Proxy segmented sub-tabs", async () => {
    vi.mocked(api.proxyStatus).mockResolvedValue({
      running: true,
      managed: false,
      port: 24860,
      host: "127.0.0.1",
      auth_enabled: false,
      circuits: [],
    });
    vi.mocked(api.getProxyFlags).mockResolvedValue({
      smart_enabled: true,
      failover_4xx: false,
      handover_auto_inject: false,
      routing_v2_exec: true,
    });
    vi.mocked(api.listProviders).mockResolvedValue([]);
    vi.mocked(api.getRoutes).mockResolvedValue(null);
    vi.mocked(api.getRoutingMatrix).mockResolvedValue({
      tool: "claude",
      provider_order: [],
      cells: [],
      override_count: 0,
      redundant_overrides: [],
      recent_unmatched: [],
      catalog_fetched_at: null,
      latest_undo_snapshot_id: null,
    });
    vi.mocked(api.listModelOverrides).mockResolvedValue([]);
    vi.mocked(api.getModelMap).mockResolvedValue({ mappings: [], models_merge: false });
    vi.mocked(api.listModelMapProfiles).mockResolvedValue([]);
    vi.mocked(api.explainRoute).mockResolvedValue({
      mode: "legacy",
      entries: [],
      excluded: [],
      resolved: null,
    });

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ConfirmProvider>
            <ProxyPage />
          </ConfirmProvider>
        </ToastProvider>
      );
    });
    await flush();

    const getTabs = () =>
      Array.from(container.querySelectorAll('[role="tablist"][aria-label="Proxy sections"] [role="tab"]'));

    const assertActiveTab = (label: string) => {
      const tabs = getTabs();
      expect(tabs).toHaveLength(3);
      for (const tab of tabs) {
        const expected = tab.textContent?.trim() === label;
        expect(tab.getAttribute("aria-selected")).toBe(expected ? "true" : "false");
        expect(tab.getAttribute("data-active")).toBe(expected ? "true" : "false");
        if (expected) {
          expect(tab.className).toContain("bg-[var(--bg-surface)]");
        } else {
          expect(tab.className).toContain("bg-transparent");
          expect(tab.className).not.toContain("bg-[var(--bg-surface)]");
        }
      }
    };

    assertActiveTab("Overview & behavior");

    // In external daemon mode, both Restart and Stop are disabled.
    const restartBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Restart"
    );
    const stopBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Stop"
    );
    expect(restartBtn?.hasAttribute("disabled")).toBe(true);
    expect(stopBtn?.hasAttribute("disabled")).toBe(true);

    await act(async () => {
      getTabs()[1]?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
    assertActiveTab("Failover routes");

    await act(async () => {
      getTabs()[2]?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    await flush();
    assertActiveTab("Routing matrix");
  });

  it("enforces four visual action tiers in ProvidersPage", async () => {
    const providers: Provider[] = [
      {
        id: "active-one",
        tool: "claude",
        base_url: "https://api.example.com",
        key_ref: "ref-1",
        protocol: "messages",
        extra: null,
        is_active: true,
      },
      {
        id: "backup-one",
        tool: "claude",
        base_url: "https://backup.example.com",
        key_ref: "ref-2",
        protocol: "chat",
        extra: null,
        is_active: false,
      },
    ];
    vi.mocked(api.getToolTabs).mockResolvedValue({
      visible_tools: null,
      resolved_visible_tools: ["claude", "codex"],
      default_tool: "claude",
    });
    vi.mocked(api.listProviders).mockResolvedValue(providers);
    vi.mocked(api.isToolDirect).mockResolvedValue(false);
    vi.mocked(api.listBackups).mockResolvedValue([]);

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ConfirmProvider>
            <ProvidersPage />
          </ConfirmProvider>
        </ToastProvider>
      );
    });
    await flush();

    const buttons = Array.from(container.querySelectorAll("button"));
    const findBtn = (label: string) =>
      buttons.find((b) => b.textContent?.trim() === label);

    const addBtn = findBtn("Add provider");
    const switchBtn = findBtn("Switch");
    const directBtn = findBtn("Direct");
    const probeBtn = findBtn("Probe");
    const editBtn = findBtn("Edit");
    const deleteBtn = findBtn("Delete");

    expect(addBtn?.className).toContain("btn-primary");
    expect(switchBtn?.className).toContain("btn-secondary");
    expect(switchBtn?.className).not.toContain("bg-[var(--accent)]");
    expect(directBtn?.className).toContain("btn-ghost");
    expect(directBtn?.className).not.toContain("amber");
    expect(probeBtn?.className).toContain("btn-ghost");
    expect(editBtn?.className).toContain("btn-ghost");
    expect(deleteBtn?.className).toContain("btn-ghost");
    expect(deleteBtn?.className).toContain("text-[var(--danger)]");

    // Provider column keeps normal names on one line while Endpoint truncates cleanly.
    const providerHeader = Array.from(container.querySelectorAll("th")).find(
      (th) => th.textContent?.trim() === "Provider"
    );
    expect(providerHeader?.className).toContain("min-w-[150px]");
    expect(providerHeader?.className).toContain("whitespace-nowrap");
    const nameEl = Array.from(container.querySelectorAll("td div")).find(
      (div) => div.textContent?.trim() === "active-one"
    );
    expect(nameEl?.className).toContain("whitespace-nowrap");
    expect(nameEl?.closest("td")?.className).toContain("whitespace-nowrap");
    const endpointEl = Array.from(container.querySelectorAll("td div")).find(
      (div) => div.textContent?.trim() === "https://api.example.com"
    );
    expect(endpointEl?.className).toContain("truncate");
    expect(endpointEl?.className).toContain("max-w-[210px]");
  });

  it("replaces Start proxy with distinct Restart/Stop DOM nodes when proxyStatus resolves", async () => {
    let resolveStatus!: (value: Awaited<ReturnType<typeof api.proxyStatus>>) => void;
    vi.mocked(api.proxyStatus).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveStatus = resolve;
        })
    );
    vi.mocked(api.getProxyFlags).mockResolvedValue({
      smart_enabled: true,
      failover_4xx: false,
      handover_auto_inject: false,
      routing_v2_exec: true,
    });

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ConfirmProvider>
            <ProxyPage />
          </ConfirmProvider>
        </ToastProvider>
      );
    });

    const startBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Start proxy"
    );
    expect(startBtn).toBeDefined();

    await act(async () => {
      resolveStatus({
        running: true,
        managed: false,
        port: 24860,
        host: "127.0.0.1",
        auth_enabled: false,
        circuits: [],
      });
    });
    await flush();

    const restartBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Restart"
    );
    const stopBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Stop"
    );
    expect(restartBtn).toBeDefined();
    expect(stopBtn).toBeDefined();
    expect(restartBtn).not.toBe(startBtn);
    expect(stopBtn).not.toBe(startBtn);
    expect(startBtn?.isConnected).toBe(false);
    expect(restartBtn?.hasAttribute("disabled")).toBe(true);
    expect(stopBtn?.hasAttribute("disabled")).toBe(true);
  });

  it("renders hollow neutral dots for unprobed catalog models in ModelMapEditor", async () => {
    const matrix: RoutingMatrixView = {
      tool: "claude",
      provider_order: ["relay-a"],
      cells: [
        {
          tier: "balanced",
          provider_id: "relay-a",
          upstream_model: "unprobed-model",
          priority: 1,
          source: "preset",
          in_catalog: false,
          circuit_open: false,
        },
      ],
      override_count: 0,
      redundant_overrides: [],
      recent_unmatched: [],
      catalog_fetched_at: null,
      latest_undo_snapshot_id: null,
    };
    vi.mocked(api.getRoutingMatrix).mockResolvedValue(matrix);
    vi.mocked(api.listModelOverrides).mockResolvedValue([]);
    vi.mocked(api.getModelMap).mockResolvedValue({ mappings: [], models_merge: false });
    vi.mocked(api.listModelMapProfiles).mockResolvedValue([]);
    vi.mocked(api.explainRoute).mockResolvedValue({
      mode: "matrix_authoritative",
      entries: [],
      excluded: [],
      resolved: null,
    });

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ConfirmProvider>
            <ModelMapEditor />
          </ConfirmProvider>
        </ToastProvider>
      );
    });
    await flush();

    const indicator = container.querySelector('[title="Not found in persisted catalog"]');
    expect(indicator).not.toBeNull();
    expect(indicator?.innerHTML).toContain("bg-transparent");
    expect(indicator?.innerHTML).toContain("border-[var(--border-strong)]");
    expect(indicator?.innerHTML).not.toContain("bg-amber-500");

    const applyPresetBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Apply preset"
    );
    expect(applyPresetBtn?.className).toContain("btn-primary");
  });

  it("uses red text link style for Clear and primary CTA for Save routes", async () => {
    vi.mocked(api.listProviders).mockResolvedValue([]);
    vi.mocked(api.getRoutes).mockResolvedValue(null);
    vi.mocked(api.explainRoute).mockResolvedValue({
      mode: "legacy",
      entries: [],
      excluded: [],
      resolved: null,
    });

    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ToastProvider>
          <ConfirmProvider>
            <RoutesEditor />
          </ConfirmProvider>
        </ToastProvider>
      );
    });
    await flush();

    const buttons = Array.from(container.querySelectorAll("button"));
    const clearBtn = buttons.find((b) => b.textContent?.trim() === "Clear");
    const saveBtn = buttons.find((b) => b.textContent?.trim() === "Save routes");
    expect(clearBtn?.className).toContain("btn-ghost");
    expect(clearBtn?.className).toContain("text-[var(--danger)]");
    expect(saveBtn?.className).toContain("btn-primary");
  });

  it("renders valid StatusDot, Badge, and SegmentedControl classes without broken var()/alpha", () => {
    const idleHtml = renderToStaticMarkup(<StatusDot tone="idle" />);
    const hollowHtml = renderToStaticMarkup(<StatusDot tone="hollow" />);
    const badgeHtml = renderToStaticMarkup(<Badge tone="accent">Primary</Badge>);
    const segHtml = renderToStaticMarkup(
      <SegmentedControl
        value="a"
        onChange={() => {}}
        options={[
          { value: "a", label: "Alpha" },
          { value: "b", label: "Beta" },
        ]}
      />
    );

    expect(idleHtml).toContain("bg-[var(--ink-muted)] opacity-45");
    expect(idleHtml).not.toContain("/45");
    expect(hollowHtml).toContain("bg-transparent border border-[var(--border-strong)]");
    expect(badgeHtml).toContain("border-[var(--accent-border)]");
    expect(badgeHtml).not.toContain("border-[var(--accent)]/25");
    expect(segHtml).toContain('role="tablist"');
    expect(segHtml).toContain('role="tab"');
  });

  it("maintains WCAG AA accent contrast and unified muted disabled button styles in index.css", async () => {
    // @ts-expect-error -- Node built-in used only in Vitest runtime without @types/node
    const fs = await import("node:fs");
    // @ts-expect-error -- Node built-in used only in Vitest runtime without @types/node
    const path = await import("node:path");
    const proc = (globalThis as { process?: { cwd: () => string } }).process;
    const cssPath = path.resolve(proc?.cwd() ?? ".", "src/index.css");
    const css = String(fs.readFileSync(cssPath, "utf8"));
    const rootBlock = css.match(/:root\s*\{([^}]+)\}/)?.[1] ?? "";
    const accent = readCssToken(rootBlock, "--accent");
    const accentHover = readCssToken(rootBlock, "--accent-hover");
    const accentSoft = readCssToken(rootBlock, "--accent-soft");
    const accentInk = readCssToken(rootBlock, "--accent-ink");

    expect(contrastRatio(accent, "#ffffff")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(accentHover, "#ffffff")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(accentInk, accentSoft)).toBeGreaterThanOrEqual(4.5);

    expect(css).toContain("--bg-disabled:");
    expect(css).toContain("--ink-disabled:");
    expect(css).toContain("--border-disabled:");
    expect(css).toContain(".btn-primary:disabled,");
    expect(css).toContain(".btn-secondary:disabled,");
    expect(css).toContain(".btn-danger:disabled");
    expect(css).toContain("background-color: var(--bg-disabled);");
    expect(css).toContain("color: var(--ink-disabled);");
    expect(css).toContain("border-color: var(--border-disabled);");
    expect(css).not.toMatch(/\.btn-(primary|secondary|danger):disabled\s*\{[^}]*opacity:\s*0\.45/);
  });
});
