import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { ModelCandidateDto } from "../types";
import { listModelCandidates } from "../api";
import { filterModelCandidates, formatCandidateMeta } from "../modelMapHelpers";
import { createRequestGate } from "../requestGuard";

export interface ModelComboboxProps {
  value: string;
  onChange: (value: string) => void;
  providerId?: string;
  candidates?: ModelCandidateDto[];
  placeholder?: string;
  autoFocus?: boolean;
  disabled?: boolean;
  ariaLabel?: string;
  className?: string;
  onEnterSelect?: () => void;
}

export default function ModelCombobox({
  value,
  onChange,
  providerId,
  candidates: externalCandidates,
  placeholder = "Type or pick upstream model…",
  autoFocus = false,
  disabled = false,
  ariaLabel,
  className = "",
  onEnterSelect,
}: ModelComboboxProps) {
  const listId = useId();
  const [fetched, setFetched] = useState<ModelCandidateDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [open, setOpen] = useState(false);
  const [highlight, setHighlight] = useState(0);
  const fetchGate = useRef(createRequestGate());
  const wrapperRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (externalCandidates !== undefined || disabled) return;
    const seq = fetchGate.current.next();
    setLoading(true);
    listModelCandidates(providerId)
      .then((rows) => {
        if (fetchGate.current.isCurrent(seq)) setFetched(rows);
      })
      .catch(() => {
        if (fetchGate.current.isCurrent(seq)) setFetched([]);
      })
      .finally(() => {
        if (fetchGate.current.isCurrent(seq)) setLoading(false);
      });
  }, [providerId, externalCandidates, disabled]);

  const sourceList = externalCandidates ?? fetched;
  const filtered = useMemo(
    () => filterModelCandidates(sourceList, value).slice(0, 60),
    [sourceList, value]
  );

  useEffect(() => {
    setHighlight(0);
  }, [value, open]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (e: MouseEvent) => {
      if (wrapperRef.current && !wrapperRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [open]);

  const selectValue = (id: string) => {
    onChange(id);
    setOpen(false);
  };

  return (
    <div ref={wrapperRef} className="relative w-full">
      <input
        type="text"
        role="combobox"
        aria-expanded={open}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-label={ariaLabel}
        autoFocus={autoFocus}
        disabled={disabled}
        className={`console-input w-full font-mono ${className}`.trim()}
        value={value}
        placeholder={placeholder}
        onFocus={() => {
          if (!disabled) setOpen(true);
        }}
        onChange={(e) => {
          onChange(e.target.value);
          if (!open) setOpen(true);
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            if (!open) {
              setOpen(true);
              return;
            }
            if (filtered.length > 0) {
              setHighlight((h) => (h + 1) % filtered.length);
            }
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            if (!open) {
              setOpen(true);
              return;
            }
            if (filtered.length > 0) {
              setHighlight((h) => (h + filtered.length - 1) % filtered.length);
            }
          } else if (e.key === "Enter") {
            if (open && filtered[highlight]) {
              e.preventDefault();
              selectValue(filtered[highlight].id);
            } else if (onEnterSelect) {
              onEnterSelect();
            }
          } else if (e.key === "Escape") {
            if (open) {
              e.stopPropagation();
              setOpen(false);
            }
          }
        }}
      />

      {open && !disabled && (
        <ul
          id={listId}
          role="listbox"
          className="absolute z-50 left-0 right-0 mt-1 max-h-56 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] shadow-xl divide-y divide-[var(--border)]/50"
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
      )}
    </div>
  );
}
