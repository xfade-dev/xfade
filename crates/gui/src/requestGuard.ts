import type { CellDiffEntry } from "./types";

/**
 * Monotonic request sequence gate to discard stale out-of-order async responses
 * when switching tabs, tools, or filter parameters rapidly.
 */
export function createRequestGate() {
  let latest = 0;
  return {
    next(): number {
      latest += 1;
      return latest;
    },
    isCurrent(seq: number): boolean {
      return seq === latest;
    },
  };
}

/** Format a CellDiffEntry action into a human-readable badge and detail string. */
export function formatCellDiffAction(action: CellDiffEntry["action"]): {
  label: string;
  detail: string;
  tone: "green" | "blue" | "red" | "amber" | "gray";
} {
  switch (action.action) {
    case "add": {
      const p = action.priority != null ? ` (p${action.priority})` : "";
      return { label: "ADD", detail: `${action.after}${p}`, tone: "green" };
    }
    case "update": {
      const bp = action.before_priority != null ? ` (p${action.before_priority})` : "";
      const ap = action.after_priority != null ? ` (p${action.after_priority})` : "";
      return {
        label: "UPDATE",
        detail: `${action.before}${bp} → ${action.after}${ap}`,
        tone: "blue",
      };
    }
    case "remove":
      return { label: "REMOVE", detail: action.before, tone: "red" };
    case "kept_manual":
      return {
        label: "KEPT MANUAL",
        detail: `${action.current} (skipped ${action.skipped_proposed})`,
        tone: "amber",
      };
    case "unchanged":
      return { label: "UNCHANGED", detail: action.current, tone: "gray" };
  }
}
