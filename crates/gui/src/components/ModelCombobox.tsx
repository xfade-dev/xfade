import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { ModelCandidateDto } from "../types";
import { listModelCandidates } from "../api";
import { filterModelCandidates, formatCandidateMeta } from "../modelMapHelpers";
import { createRequestGate } from "../requestGuard";

export interface ModelComboboxProps {
  providerId?: string;
  tool?: string;
  refreshKey?: number;
  candidates?: ModelCandidateDto[];
  value: string;
  onChange: (value: string) => void;
  onEnterSelect?: () => void;
  placeholder?: string;
  disabled?: boolean;
  autoFocus?: boolean;
  className?: string;
  ariaLabel?: string;
}

interface DropdownRect {
  top?: number;
  bottom?: number;
  left: number;
  width: number;
  maxHeight: number;
}

const PREFERRED_MAX_HEIGHT = 224;
const VIEWPORT_MARGIN = 8;
const DROPDOWN_GAP = 4;
const MIN_FLIP_SPACE = 160;

function computeDropdownRect(el: HTMLElement): DropdownRect {
  const r = el.getBoundingClientRect();
  const viewportHeight =
    typeof window !== "undefined" ? window.innerHeight : PREFERRED_MAX_HEIGHT + 100;
  const spaceBelow = viewportHeight - r.bottom - VIEWPORT_MARGIN;
  const spaceAbove = r.top - VIEWPORT_MARGIN;

  if (spaceBelow < MIN_FLIP_SPACE && spaceAbove > spaceBelow) {
    return {
      bottom: Math.max(VIEWPORT_MARGIN, viewportHeight - r.top + DROPDOWN_GAP),
      left: r.left,
      width: r.width,
      maxHeight: Math.max(96, Math.min(PREFERRED_MAX_HEIGHT, spaceAbove - DROPDOWN_GAP)),
    };
  }

  return {
    top: r.bottom + DROPDOWN_GAP,
    left: r.left,
    width: r.width,
    maxHeight: Math.max(96, Math.min(PREFERRED_MAX_HEIGHT, spaceBelow - DROPDOWN_GAP)),
  };
}

function sameRect(a: DropdownRect | null, b: DropdownRect): boolean {
  return (
    a !== null &&
    a.top === b.top &&
    a.bottom === b.bottom &&
    a.left === b.left &&
    a.width === b.width &&
    a.maxHeight === b.maxHeight
  );
}

export default function ModelCombobox({
  providerId,
  tool,
  refreshKey = 0,
  candidates: externalCandidates,
  value,
  onChange,
  onEnterSelect,
  placeholder = "Model ID",
  disabled = false,
  autoFocus = false,
  className = "",
  ariaLabel,
}: ModelComboboxProps) {
  const listId = useId();
  const [fetched, setFetched] = useState<ModelCandidateDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [open, setOpen] = useState(false);
  const [highlight, setHighlight] = useState(-1);
  const [rect, setRect] = useState<DropdownRect | null>(null);
  const fetchGate = useRef(createRequestGate());
  const wrapperRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);

  const updateRect = useCallback(() => {
    const el = inputRef.current;
    if (!el) return;
    const next = computeDropdownRect(el);
    setRect((prev) => (sameRect(prev, next) ? prev : next));
  }, []);

  useEffect(() => {
    if (externalCandidates !== undefined || disabled) return;
    const seq = fetchGate.current.next();
    setLoading(true);
    listModelCandidates(providerId, tool)
      .then((rows) => {
        if (fetchGate.current.isCurrent(seq)) setFetched(rows);
      })
      .catch(() => {
        if (fetchGate.current.isCurrent(seq)) setFetched([]);
      })
      .finally(() => {
        if (fetchGate.current.isCurrent(seq)) setLoading(false);
      });
  }, [providerId, tool, refreshKey, externalCandidates, disabled]);

  useEffect(() => {
    const gate = fetchGate.current;
    return () => {
      gate.next();
    };
  }, []);

  const sourceList = externalCandidates ?? fetched;
  const filtered = useMemo(
    () => filterModelCandidates(sourceList, value).slice(0, 60),
    [sourceList, value]
  );

  useEffect(() => {
    setHighlight(-1);
  }, [value, open]);

  useEffect(() => {
    if (!open || highlight < 0) return;
    const activeEl = listRef.current?.children.item(highlight) as HTMLElement | null;
    activeEl?.scrollIntoView?.({ block: "nearest" });
  }, [open, highlight]);

  useEffect(() => {
    if (!open) return;
    updateRect();
    const onDocDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        wrapperRef.current &&
        !wrapperRef.current.contains(target) &&
        (!listRef.current || !listRef.current.contains(target))
      ) {
        setOpen(false);
      }
    };
    const onReposition = (e: Event) => {
      if (e.target === listRef.current) return;
      updateRect();
    };
    document.addEventListener("mousedown", onDocDown);
    window.addEventListener("resize", onReposition);
    window.addEventListener("scroll", onReposition, true);
    return () => {
      document.removeEventListener("mousedown", onDocDown);
      window.removeEventListener("resize", onReposition);
      window.removeEventListener("scroll", onReposition, true);
    };
  }, [open, updateRect]);

  const selectValue = (id: string) => {
    onChange(id);
    setOpen(false);
    setHighlight(-1);
  };

  const dropdown =
    open && !disabled && rect ? (
      <ul
        ref={listRef}
        id={listId}
        role="listbox"
        style={{
          position: "fixed",
          top: rect.top,
          bottom: rect.bottom,
          left: rect.left,
          width: rect.width,
          maxHeight: rect.maxHeight,
        }}
        className="z-[100] overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] shadow-xl divide-y divide-[var(--border)]/50"
        onMouseDown={(e) => {
          // Keep focus on the input when dragging the scrollbar or clicking empty/status rows.
          e.preventDefault();
        }}
      >
        {loading && filtered.length === 0 ? (
          <li className="px-3 py-2 text-xs text-[var(--ink-muted)]">
            Loading candidates…
          </li>
        ) : filtered.length === 0 ? (
          <li className="px-3 py-2 text-xs text-[var(--ink-muted)]">
            No cached models — type custom ID or refresh catalog
          </li>
        ) : (
          filtered.map((item, idx) => {
            const active = idx === highlight;
            return (
              <li
                key={item.id}
                role="option"
                aria-selected={active}
                className={`px-3 py-1.5 cursor-pointer flex items-center justify-between gap-2 text-xs ${
                  active
                    ? "bg-[var(--accent)]/15 text-[var(--ink-primary)]"
                    : "text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                }`}
                onMouseEnter={() => setHighlight(idx)}
                onMouseDown={(e) => {
                  e.preventDefault();
                  selectValue(item.id);
                }}
              >
                <span className="font-mono truncate">{item.id}</span>
                <span className="text-[10.5px] text-[var(--ink-muted)] shrink-0 font-mono">
                  {formatCandidateMeta(item)}
                </span>
              </li>
            );
          })
        )}
      </ul>
    ) : null;

  return (
    <div ref={wrapperRef} className="relative w-full">
      <input
        ref={inputRef}
        type="text"
        role="combobox"
        aria-expanded={open}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-label={ariaLabel}
        disabled={disabled}
        autoFocus={autoFocus}
        className={`console-input w-full font-mono ${className}`.trim()}
        value={value}
        placeholder={placeholder}
        onFocus={() => {
          if (!disabled) {
            updateRect();
            setOpen(true);
          }
        }}
        onBlur={(e) => {
          const next = e.relatedTarget as Node | null;
          if (
            !wrapperRef.current?.contains(next) &&
            !listRef.current?.contains(next)
          ) {
            setOpen(false);
          }
        }}
        onChange={(e) => {
          onChange(e.target.value);
          if (!open) {
            updateRect();
            setOpen(true);
          }
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            if (!open) {
              updateRect();
              setOpen(true);
              return;
            }
            if (filtered.length > 0) {
              setHighlight((h) => (h < 0 ? 0 : (h + 1) % filtered.length));
            }
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            if (!open) {
              updateRect();
              setOpen(true);
              return;
            }
            if (filtered.length > 0) {
              setHighlight((h) =>
                h <= 0 ? filtered.length - 1 : (h - 1) % filtered.length
              );
            }
          } else if (e.key === "Enter") {
            if (open && highlight >= 0 && filtered[highlight]) {
              e.preventDefault();
              selectValue(filtered[highlight].id);
            } else {
              setOpen(false);
              if (onEnterSelect) onEnterSelect();
            }
          } else if (e.key === "Escape") {
            if (open) {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
            }
          }
        }}
      />

      {dropdown && typeof document !== "undefined"
        ? createPortal(dropdown, document.body)
        : null}
    </div>
  );
}
