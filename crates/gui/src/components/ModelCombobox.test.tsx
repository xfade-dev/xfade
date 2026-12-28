import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ModelCandidateDto } from "../types";

vi.mock("../api", () => ({
  listModelCandidates: vi.fn(() => Promise.resolve([])),
}));

import { listModelCandidates } from "../api";
import ModelCombobox from "./ModelCombobox";

const CANDIDATES: ModelCandidateDto[] = [
  { id: "claude-sonnet-4-5", source: "catalog", context_window: 200000 },
  { id: "claude-opus-4-6", source: "history", context_window: null },
  { id: "claude-haiku-4-5", source: "configured", context_window: null },
];

function ControlledCombobox({
  initial = "",
  candidates = CANDIDATES,
  onEnterSelect,
}: {
  initial?: string;
  candidates?: ModelCandidateDto[];
  onEnterSelect?: () => void;
}) {
  const [val, setVal] = useState(initial);
  return (
    <ModelCombobox
      value={val}
      candidates={candidates}
      onChange={setVal}
      onEnterSelect={onEnterSelect}
      ariaLabel="Upstream model"
    />
  );
}

describe("ModelCombobox interactions", () => {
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

  it("does not highlight first item initially and selects item 0 on first ArrowDown", async () => {
    const onEnterSelect = vi.fn();
    root = createRoot(container);
    await act(async () => {
      root?.render(<ControlledCombobox onEnterSelect={onEnterSelect} />);
    });

    const input = container.querySelector("input") as HTMLInputElement;
    await act(async () => {
      input.focus();
    });

    const options = () =>
      Array.from(document.body.querySelectorAll('ul[role="listbox"] li[role="option"]'));
    expect(options()).toHaveLength(3);
    expect(options().every((li) => li.getAttribute("aria-selected") === "false")).toBe(
      true
    );

    // First ArrowDown highlights index 0 (does not skip it)
    await act(async () => {
      input.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })
      );
    });
    expect(options()[0].getAttribute("aria-selected")).toBe("true");
    expect(options()[1].getAttribute("aria-selected")).toBe("false");

    // Enter selects highlighted item 0 without triggering form submit
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(input.value).toBe("claude-sonnet-4-5");
    expect(onEnterSelect).not.toHaveBeenCalled();
    expect(document.body.querySelector('ul[role="listbox"]')).toBeNull();
  });

  it("submits typed value on Enter when no option was navigated, and ignores IME composing Enter", async () => {
    const onEnterSelect = vi.fn();
    root = createRoot(container);
    await act(async () => {
      root?.render(<ControlledCombobox initial="custom-id" onEnterSelect={onEnterSelect} />);
    });

    const input = container.querySelector("input") as HTMLInputElement;
    await act(async () => {
      input.focus();
    });

    // IME composing Enter is ignored
    await act(async () => {
      const evt = new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        isComposing: true,
      });
      input.dispatchEvent(evt);
    });
    expect(onEnterSelect).not.toHaveBeenCalled();

    // Regular Enter without navigating submits custom value
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(onEnterSelect).toHaveBeenCalledTimes(1);
    expect(input.value).toBe("custom-id");
  });

  it("prevents default on listbox mousedown so scrollbar dragging does not close dropdown", async () => {
    root = createRoot(container);
    await act(async () => {
      root?.render(<ControlledCombobox />);
    });

    const input = container.querySelector("input") as HTMLInputElement;
    await act(async () => {
      input.focus();
    });

    const listbox = document.body.querySelector('ul[role="listbox"]') as HTMLUListElement;
    expect(listbox).not.toBeNull();

    const downEvt = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    await act(async () => {
      listbox.dispatchEvent(downEvt);
    });
    expect(downEvt.defaultPrevented).toBe(true);
    expect(document.body.querySelector('ul[role="listbox"]')).not.toBeNull();
  });

  it("flips portal dropdown upward when near the bottom of the viewport", async () => {
    const origHeight = window.innerHeight;
    Object.defineProperty(window, "innerHeight", { value: 500, configurable: true });
    try {
      root = createRoot(container);
      await act(async () => {
        root?.render(<ControlledCombobox />);
      });
      const input = container.querySelector("input") as HTMLInputElement;
      vi.spyOn(input, "getBoundingClientRect").mockReturnValue({
        top: 440,
        bottom: 472,
        left: 20,
        right: 320,
        width: 300,
        height: 32,
        x: 20,
        y: 440,
        toJSON: () => ({}),
      });

      await act(async () => {
        input.focus();
      });

      const listbox = document.body.querySelector('ul[role="listbox"]') as HTMLUListElement;
      expect(listbox).not.toBeNull();
      expect(listbox.style.top).toBe("");
      expect(listbox.style.bottom).toBe("64px");
    } finally {
      Object.defineProperty(window, "innerHeight", {
        value: origHeight,
        configurable: true,
      });
    }
  });

  it("refetches candidates with tool scope when refreshKey increments", async () => {
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <ModelCombobox
          providerId="relay-a"
          tool="claude"
          refreshKey={0}
          value=""
          onChange={() => {}}
        />
      );
    });
    expect(listModelCandidates).toHaveBeenLastCalledWith("relay-a", "claude");

    await act(async () => {
      root?.render(
        <ModelCombobox
          providerId="relay-a"
          tool="claude"
          refreshKey={1}
          value=""
          onChange={() => {}}
        />
      );
    });
    expect(listModelCandidates).toHaveBeenCalledTimes(2);
    expect(listModelCandidates).toHaveBeenLastCalledWith("relay-a", "claude");
  });
});
