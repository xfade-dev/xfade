import type { ReactNode } from "react";
import type { ProxyStatus, TrustState } from "../types";
import { useTheme } from "../theme";
import {
  BarChartIcon,
  LayersIcon,
  MonitorIcon,
  MoonIcon,
  NetworkIcon,
  RefreshIcon,
  ScrollTextIcon,
  ShieldIcon,
  SlidersIcon,
  SunIcon,
  XfadeMark,
} from "./Icons";
import { StatusDot } from "./ui";

export type Page = "providers" | "proxy" | "stats" | "logs" | "settings";

interface LayoutProps {
  active: Page;
  onNavigate: (p: Page) => void;
  onOpenSecurity: () => void;
  proxyStatus: ProxyStatus | null;
  trustState: TrustState | null;
  onRestartProxy: () => void;
  restartingProxy?: boolean;
  children: ReactNode;
}

const NAV: { key: Page; label: string; icon: typeof LayersIcon }[] = [
  { key: "providers", label: "Providers", icon: LayersIcon },
  { key: "proxy", label: "Proxy", icon: NetworkIcon },
  { key: "stats", label: "Stats", icon: BarChartIcon },
  { key: "logs", label: "Logs", icon: ScrollTextIcon },
  { key: "settings", label: "Settings", icon: SlidersIcon },
];

const TRUST_STYLE: Record<TrustState, { label: string; cls: string }> = {
  Guarded: {
    label: "Guarded",
    cls: "bg-[var(--success-soft)] text-emerald-700 dark:text-emerald-300 border-emerald-500/25 hover:border-emerald-500/45",
  },
  Direct: {
    label: "Direct",
    cls: "bg-[var(--warning-soft)] text-amber-700 dark:text-amber-300 border-amber-500/30 hover:border-amber-500/50",
  },
  Exposed: {
    label: "Exposed",
    cls: "bg-[var(--danger-soft)] text-red-700 dark:text-red-300 border-red-500/30 hover:border-red-500/50",
  },
};

export default function Layout({
  active,
  onNavigate,
  onOpenSecurity,
  proxyStatus,
  trustState,
  onRestartProxy,
  restartingProxy = false,
  children,
}: LayoutProps) {
  const { mode, cycleTheme } = useTheme();
  const running = proxyStatus?.running ?? false;
  const managed = proxyStatus?.managed ?? false;
  const authError = proxyStatus?.auth_error ?? false;
  const trust = trustState ? TRUST_STYLE[trustState] : null;
  const statusTone = !running ? "idle" : authError ? "amber" : "green";

  const ThemeIcon = mode === "dark" ? MoonIcon : mode === "light" ? SunIcon : MonitorIcon;
  const themeLabel = mode === "dark" ? "Dark" : mode === "light" ? "Light" : "System";

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-[var(--bg-canvas)] text-[var(--ink-primary)]">
      <aside className="w-56 shrink-0 border-r border-[var(--border)] bg-[var(--bg-rail)] flex flex-col select-none">
        <div className="px-4 pt-5 pb-4 flex items-center gap-2.5">
          <XfadeMark size={24} />
          <div className="leading-none">
            <div className="text-[15px] font-semibold tracking-tight text-[var(--ink-primary)]">
              Xfade
            </div>
            <div className="text-[11px] text-[var(--ink-muted)] mt-0.5">
              AI context console
            </div>
          </div>
        </div>

        <nav aria-label="Primary" className="px-2.5 space-y-0.5 flex-1">
          {NAV.map((item) => {
            const Icon = item.icon;
            const isActive = active === item.key;
            return (
              <button
                key={item.key}
                type="button"
                aria-current={isActive ? "page" : undefined}
                data-active={isActive ? "true" : "false"}
                onClick={() => onNavigate(item.key)}
                className={`relative w-full flex items-center gap-2.5 px-3 py-2 rounded-lg text-[13px] font-medium ${
                  isActive
                    ? "bg-[var(--accent-soft)] text-[var(--accent-ink)]"
                    : "bg-transparent text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
                }`}
              >
                {isActive && (
                  <span
                    aria-hidden="true"
                    className="absolute left-0 top-1.5 bottom-1.5 w-[3px] rounded-r bg-[var(--accent)]"
                  />
                )}
                <Icon
                  size={16}
                  className={isActive ? "text-[var(--accent)]" : "text-[var(--ink-muted)]"}
                />
                <span>{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div className="p-3 border-t border-[var(--border)] space-y-2">
          <div className="rounded-lg bg-[var(--bg-subtle)] border border-[var(--border)] px-2.5 py-2">
            <div className="flex items-center justify-between gap-1.5">
              <button
                type="button"
                onClick={() => onNavigate("proxy")}
                className="flex items-center gap-2 text-xs text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] truncate min-w-0"
                title={
                  !running
                    ? "Local proxy stopped"
                    : authError
                      ? "Local proxy running (auth token mismatch)"
                      : managed
                        ? "Local proxy running (managed daemon)"
                        : "Local proxy running (external process)"
                }
              >
                <StatusDot tone={statusTone} pulse={running && !authError} />
                <span className="font-mono tabular-nums truncate">
                  {!running
                    ? "Proxy stopped"
                    : authError
                      ? `:${proxyStatus?.port ?? 24860} auth!`
                      : `:${proxyStatus?.port ?? 24860}${managed ? "" : " ext"}`}
                </span>
              </button>
              {running && managed && (
                <button
                  type="button"
                  onClick={onRestartProxy}
                  disabled={restartingProxy}
                  title="Restart local daemon"
                  aria-label="Restart local daemon"
                  className="p-1 rounded-md text-[var(--ink-muted)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-surface)] disabled:opacity-40 transition-colors"
                >
                  <RefreshIcon
                    size={13}
                    className={restartingProxy ? "animate-spin" : ""}
                  />
                </button>
              )}
            </div>
          </div>

          {trust && (
            <button
              type="button"
              onClick={onOpenSecurity}
              className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg border text-xs font-medium transition-colors ${trust.cls}`}
              title="Open Security Doctor"
            >
              <span className="flex items-center gap-1.5">
                <ShieldIcon size={13} />
                <span>Trust</span>
              </span>
              <span>{trust.label}</span>
            </button>
          )}

          <button
            type="button"
            onClick={cycleTheme}
            title={`Theme: ${themeLabel} (click to switch)`}
            className="w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg text-xs text-[var(--ink-muted)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
          >
            <span className="flex items-center gap-1.5">
              <ThemeIcon size={13} />
              <span>Appearance</span>
            </span>
            <span className="font-medium text-[var(--ink-secondary)]">{themeLabel}</span>
          </button>
        </div>
      </aside>

      <main className="flex-1 overflow-y-auto overflow-x-hidden">
        <div className="max-w-[1160px] mx-auto px-7 py-6">{children}</div>
      </main>
    </div>
  );
}
