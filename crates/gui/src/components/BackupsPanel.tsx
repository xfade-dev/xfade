import { useCallback, useEffect, useState } from "react";
import type { ToolKind } from "../types";
import { listBackups, restoreBackup } from "../api";
import { useConfirm } from "./ConfirmDialog";
import { useToast } from "./Toast";
import { ChevronDownIcon, ChevronRightIcon } from "./Icons";
import { Badge } from "./ui";

interface BackupsPanelProps {
  tool: ToolKind;
  onRestored?: () => void;
}

export default function BackupsPanel({ tool, onRestored }: BackupsPanelProps) {
  const { showToast } = useToast();
  const confirm = useConfirm();
  const [open, setOpen] = useState(false);
  const [backups, setBackups] = useState<string[]>([]);
  const [restoring, setRestoring] = useState<string | null>(null);

  const refresh = useCallback(() => {
    listBackups(tool)
      .then(setBackups)
      .catch((e) => showToast(String(e), "error"));
  }, [tool, showToast]);

  useEffect(() => {
    if (open) refresh();
  }, [open, refresh]);

  const restore = async (path: string) => {
    const ok = await confirm({
      title: "Restore configuration backup?",
      message: `Restore ${path}?\n\nThe current ${tool} configuration file will be overwritten.`,
      confirmLabel: "Restore backup",
      destructive: true,
    });
    if (!ok) return;
    setRestoring(path);
    try {
      await restoreBackup(tool, path);
      showToast(`Restored backup for ${tool}`, "success");
      refresh();
      onRestored?.();
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setRestoring(null);
    }
  };

  return (
    <div className="console-panel overflow-hidden">
      <button
        type="button"
        className="w-full px-4 py-3 flex items-center justify-between text-[13px] font-medium text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]/60 transition-colors"
        onClick={() => setOpen((o) => !o)}
      >
        <span className="flex items-center gap-2">
          {open ? <ChevronDownIcon size={14} /> : <ChevronRightIcon size={14} />}
          <span>Config backups</span>
          <Badge mono tone="neutral">
            {tool}
          </Badge>
        </span>
        <span className="text-xs text-[var(--ink-muted)]">
          {open ? `${backups.length} saved` : "Expand"}
        </span>
      </button>

      {open && (
        <div className="px-4 pb-4 pt-1 border-t border-[var(--border)]">
          {backups.length === 0 ? (
            <div className="py-3 text-xs text-[var(--ink-muted)]">
              No backups yet. A snapshot is automatically captured before every provider switch.
            </div>
          ) : (
            <ul className="divide-y divide-[var(--border)]">
              {backups.map((b) => (
                <li
                  key={b}
                  className="py-2 flex items-center justify-between gap-3 text-xs"
                >
                  <span className="font-mono text-[var(--ink-secondary)] truncate" title={b}>
                    {b}
                  </span>
                  <button
                    type="button"
                    className="btn-secondary py-1 px-2.5 text-xs shrink-0"
                    disabled={restoring !== null}
                    onClick={() => restore(b)}
                  >
                    {restoring === b ? "Restoring…" : "Restore"}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
