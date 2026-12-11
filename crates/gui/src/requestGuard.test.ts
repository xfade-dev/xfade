import { describe, expect, it } from "vitest";
import { createRequestGate, formatCellDiffAction } from "./requestGuard";

describe("requestGuard & cell diff formatting", () => {
  it("tracks latest request sequence and invalidates stale responses", () => {
    const gate = createRequestGate();
    const s1 = gate.next();
    expect(gate.isCurrent(s1)).toBe(true);
    const s2 = gate.next();
    expect(gate.isCurrent(s1)).toBe(false);
    expect(gate.isCurrent(s2)).toBe(true);
  });

  it("formats all CellDiffEntry actions into structured labels", () => {
    expect(
      formatCellDiffAction({ action: "add", after: "claude-opus-4", priority: 1 })
    ).toEqual({
      label: "ADD",
      detail: "claude-opus-4 (p1)",
      tone: "green",
    });

    expect(
      formatCellDiffAction({
        action: "update",
        before: "sonnet-3.5",
        after: "sonnet-4",
        before_priority: 2,
        after_priority: 1,
      })
    ).toEqual({
      label: "UPDATE",
      detail: "sonnet-3.5 (p2) → sonnet-4 (p1)",
      tone: "blue",
    });

    expect(
      formatCellDiffAction({ action: "remove", before: "old-model" })
    ).toEqual({
      label: "REMOVE",
      detail: "old-model",
      tone: "red",
    });

    expect(
      formatCellDiffAction({
        action: "kept_manual",
        current: "pinned-model",
        skipped_proposed: "auto-model",
      })
    ).toEqual({
      label: "KEPT MANUAL",
      detail: "pinned-model (skipped auto-model)",
      tone: "amber",
    });

    expect(
      formatCellDiffAction({ action: "unchanged", current: "same-model" })
    ).toEqual({
      label: "UNCHANGED",
      detail: "same-model",
      tone: "gray",
    });
  });
});
