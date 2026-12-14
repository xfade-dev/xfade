import { describe, it, expect } from "vitest";
import type { ToolTabsDto } from "./types";
import {
  ALL_TOOLS,
  partitionTools,
  resolveToolRailState,
  togglePinnedTool,
} from "./toolRail";

function baseTabs(overrides: Partial<ToolTabsDto> = {}): ToolTabsDto {
  return {
    visible_tools: null,
    resolved_visible_tools: ["claude", "codex"],
    default_tool: "claude",
    ...overrides,
  };
}

describe("toolRail", () => {
  it("resolves default tool and auto mode from ToolTabsDto", () => {
    const onlyCline = resolveToolRailState(
      baseTabs({
        visible_tools: null,
        resolved_visible_tools: ["claude", "codex", "cline"],
        default_tool: "cline",
      })
    );
    expect(onlyCline).toEqual({
      defaultTool: "cline",
      resolvedVisibleTools: ["claude", "codex", "cline"],
      isAutoMode: true,
    });

    const emptyDefaults = resolveToolRailState(
      baseTabs({
        visible_tools: ["claude"],
        resolved_visible_tools: ["claude"],
        default_tool: "claude",
      })
    );
    expect(emptyDefaults.isAutoMode).toBe(false);
    expect(emptyDefaults.resolvedVisibleTools).toEqual(["claude"]);
  });

  it("partitions shown and hidden tools while always keeping active tool shown", () => {
    const { shown, hidden } = partitionTools(["claude", "codex"], "cline");
    expect(shown.map((t) => t.key)).toEqual(["claude", "codex", "cline"]);
    expect(hidden.map((t) => t.key)).toEqual(
      ALL_TOOLS.map((t) => t.key).filter(
        (k) => k !== "claude" && k !== "codex" && k !== "cline"
      )
    );
  });

  it("toggles pinned tools in canonical order", () => {
    expect(togglePinnedTool(["claude"], "agy")).toEqual(["claude", "agy"]);
    expect(togglePinnedTool(["claude", "agy"], "claude")).toEqual(["agy"]);
    expect(togglePinnedTool(["agy"], "agy")).toEqual([]);
  });
});
