import type { ToolKind, ToolTabsDto } from "./types";

export interface ToolOption {
  key: ToolKind;
  label: string;
}

export const ALL_TOOLS: ToolOption[] = [
  { key: "claude", label: "Claude Code" },
  { key: "codex", label: "Codex" },
  { key: "opencode", label: "OpenCode" },
  { key: "pi", label: "Pi" },
  { key: "omp", label: "Oh My Pi" },
  { key: "aider", label: "Aider" },
  { key: "cline", label: "Cline" },
  { key: "hermes", label: "Hermes Agent" },
  { key: "openclaw", label: "OpenClaw" },
  { key: "agy", label: "Antigravity" },
];

export interface ToolRailState {
  defaultTool: ToolKind;
  resolvedVisibleTools: ToolKind[];
  isAutoMode: boolean;
}

export function resolveToolRailState(tabs: ToolTabsDto): ToolRailState {
  return {
    defaultTool: tabs.default_tool ?? "claude",
    resolvedVisibleTools: tabs.resolved_visible_tools ?? ["claude", "codex"],
    isAutoMode: tabs.visible_tools == null,
  };
}

/**
 * Split canonical tools into `shown` (configured/auto visible tools plus the
 * active tool so switching to a hidden tool keeps it reachable in the bar) and
 * `hidden` (exposed via the "More" dropdown menu).
 */
export function partitionTools(
  visibleTools: ToolKind[],
  activeTool: ToolKind
): { shown: ToolOption[]; hidden: ToolOption[] } {
  const visibleSet = new Set<ToolKind>(visibleTools);
  visibleSet.add(activeTool);
  const shown: ToolOption[] = [];
  const hidden: ToolOption[] = [];
  for (const t of ALL_TOOLS) {
    if (visibleSet.has(t.key)) {
      shown.push(t);
    } else {
      hidden.push(t);
    }
  }
  return { shown, hidden };
}

/**
 * Toggle a tool in an explicit visible-tools list while preserving canonical
 * `ALL_TOOLS` order.
 */
export function togglePinnedTool(
  currentVisible: ToolKind[],
  target: ToolKind
): ToolKind[] {
  const next = new Set<ToolKind>(currentVisible);
  if (next.has(target)) {
    next.delete(target);
  } else {
    next.add(target);
  }
  return ALL_TOOLS.map((t) => t.key).filter((k) => next.has(k));
}
