import { useCallback, useEffect, useState } from "react";
import type { ToolKind } from "../types";
import { listBackups, restoreBackup } from "../api";
import { useConfirm } from "./ConfirmDialog";
import { useToast } from "./Toast";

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
      title: "Restore Backup?",
      message: `Restore ${path}?\n\nThe current tool config will be overwritten.`,
      confirmLabel: "Restore",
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
    <div className="mt-6 border-t pt-4">
      <button
        className="text-sm text-gray-600 hover:text-gray-900"
        onClick={() => setOpen((o) => !o)}
      >
        {open ? "▼" : "▶"} Backups ({tool})
      </button>
      {open && (
        <div className="mt-2">
          {backups.length === 0 ? (
            <div className="text-sm text-gray-400">No backups (auto-created on provider switch)</div>
          ) : (
            <ul className="space-y-1">
              {backups.map((b) => (
                <li
                  key={b}
                  className="flex items-center justify-between text-sm bg-gray-50 px-2 py-1 rounded"
                >
                  <span className="font-mono text-xs truncate mr-2">{b}</span>
                  <button
                    className="text-xs px-2 py-0.5 rounded border hover:bg-gray-100 disabled:opacity-40"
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
