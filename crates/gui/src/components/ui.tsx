import type { ReactNode } from "react";

export type Tone = "neutral" | "accent" | "green" | "amber" | "red";

const TONE_CLASSES: Record<Tone, string> = {
  neutral:
    "bg-[var(--bg-subtle)] text-[var(--ink-secondary)] border-[var(--border)]",
  accent:
    "bg-[var(--accent-soft)] text-[var(--accent-ink)] border-[var(--accent-border)]",
  green:
    "bg-[var(--success-soft)] text-emerald-700 dark:text-emerald-300 border-emerald-500/25",
  amber:
    "bg-[var(--warning-soft)] text-amber-700 dark:text-amber-300 border-amber-500/30",
  red: "bg-[var(--danger-soft)] text-red-700 dark:text-red-300 border-red-500/30",
};

export function Badge({
  children,
  tone = "neutral",
  mono = false,
  className = "",
  title,
}: {
  children: ReactNode;
  tone?: Tone;
  mono?: boolean;
  className?: string;
  title?: string;
}) {
  return (
    <span
      title={title}
      className={`inline-flex items-center gap-1 px-2 py-0.5 text-[11px] font-medium rounded-md border ${
        mono ? "font-mono tabular-nums" : ""
      } ${TONE_CLASSES[tone]} ${className}`}
    >
      {children}
    </span>
  );
}

export function StatusDot({
  tone,
  pulse = false,
}: {
  tone: "green" | "amber" | "red" | "idle" | "hollow";
  pulse?: boolean;
}) {
  const color =
    tone === "green"
      ? "bg-emerald-500"
      : tone === "amber"
        ? "bg-amber-500"
        : tone === "red"
          ? "bg-red-500"
          : tone === "hollow"
            ? "bg-transparent border border-[var(--border-strong)]"
            : "bg-[var(--ink-muted)] opacity-45";
  return (
    <span className="relative inline-flex h-2 w-2 shrink-0">
      {pulse && tone === "green" && (
        <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-emerald-400 opacity-50" />
      )}
      <span className={`relative inline-flex rounded-full h-2 w-2 ${color}`} />
    </span>
  );
}

export function Switch({
  checked,
  disabled = false,
  onChange,
  ariaLabel,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
  ariaLabel?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors duration-150 ${
        checked
          ? "bg-[var(--accent)] border-[var(--accent)]"
          : "bg-[var(--bg-subtle)] border-[var(--border-strong)]"
      } ${disabled ? "opacity-45 cursor-not-allowed" : "cursor-pointer"}`}
    >
      <span
        className={`inline-block h-3.5 w-3.5 rounded-full bg-white shadow-sm transition-transform duration-150 ${
          checked ? "translate-x-[18px]" : "translate-x-[2px]"
        }`}
      />
    </button>
  );
}

export function SegmentedControl<T extends string | number>({
  options,
  value,
  onChange,
  size = "sm",
  ariaLabel,
}: {
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (next: T) => void;
  size?: "xs" | "sm";
  ariaLabel?: string;
}) {
  const pad = size === "xs" ? "px-2.5 py-1 text-xs" : "px-3 py-1.5 text-[13px]";
  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      className="inline-flex items-center p-0.5 rounded-lg bg-[var(--bg-subtle)] border border-[var(--border)]"
    >
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={String(opt.value)}
            type="button"
            role="tab"
            aria-selected={active}
            data-active={active ? "true" : "false"}
            onClick={() => onChange(opt.value)}
            className={`${pad} rounded-md font-medium whitespace-nowrap ${
              active
                ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-sm"
                : "bg-transparent text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
            }`}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}
