import { useEffect, useState } from "react";
import type { PresetDto, Provider, ProviderProtocol, ToolKind } from "../types";
import { listPresets, probeModelsAdhoc, probeProviderModels } from "../api";
import { RefreshIcon, XIcon } from "./Icons";
import { Switch } from "./ui";

export interface ProviderFormProps {
  tool: ToolKind;
  editing: Provider | null;
  cachedModels?: string[];
  onClose: () => void;
  onSave: (input: {
    id: string;
    tool: ToolKind;
    base_url: string | null;
    key: string | null;
    protocol: ProviderProtocol | null;
    extra: unknown;
    official?: boolean;
  }) => Promise<void>;
}

function readExtraObject(extra: unknown): Record<string, unknown> {
  return extra && typeof extra === "object" && !Array.isArray(extra)
    ? { ...(extra as Record<string, unknown>) }
    : {};
}

export default function ProviderForm({
  tool,
  editing,
  cachedModels = [],
  onClose,
  onSave,
}: ProviderFormProps) {
  const initialExtra = readExtraObject(editing?.extra);
  const initialModel =
    typeof initialExtra.model === "string" ? initialExtra.model : "";

  const [id, setId] = useState(editing?.id ?? "");
  const [baseUrl, setBaseUrl] = useState(editing?.base_url ?? "");
  const [key, setKey] = useState("");
  const [protocol, setProtocol] = useState<ProviderProtocol | "">(
    editing?.protocol ?? ""
  );
  const [model, setModel] = useState(initialModel);
  const [extraText, setExtraText] = useState(
    editing && editing.extra && typeof editing.extra === "object"
      ? JSON.stringify(editing.extra, null, 2)
      : ""
  );
  const [official, setOfficial] = useState(editing ? editing.base_url === null : false);
  const [presets, setPresets] = useState<PresetDto[]>([]);
  const [probedModels, setProbedModels] = useState<string[]>(cachedModels);
  const [probing, setProbing] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    listPresets(tool).then(setPresets).catch(() => {});
  }, [tool]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  const applyPreset = (p: PresetDto | null) => {
    if (!p || editing) return;
    setId(p.id);
    setBaseUrl(p.base_url ?? "");
    setOfficial(p.is_official);
    setProtocol("");
    const ex = readExtraObject(p.extra);
    setModel(typeof ex.model === "string" ? ex.model : "");
    setExtraText(
      p.extra && typeof p.extra === "object" ? JSON.stringify(p.extra, null, 2) : ""
    );
  };

  const probeModels = async () => {
    setErr(null);
    if (!official && !baseUrl.trim()) {
      setErr("Base URL is required before probing models.");
      return;
    }
    setProbing(true);
    try {
      const models = editing
        ? await probeProviderModels(tool, editing.id, {
            baseUrl: official ? null : baseUrl.trim() || null,
            apiKey: key.trim() || null,
            protocol: protocol || null,
          })
        : await probeModelsAdhoc(baseUrl, key.trim() || null, protocol || null);
      setProbedModels(models);
      if (models.length === 0) {
        setErr("No models returned from /v1/models.");
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setProbing(false);
    }
  };

  const submit = async () => {
    setErr(null);
    if (!id.trim()) {
      setErr("Provider name is required.");
      return;
    }
    if (editing && !official && !baseUrl.trim()) {
      setErr("Base URL is required unless Official login is enabled.");
      return;
    }
    let extraObj: Record<string, unknown> = {};
    if (extraText.trim()) {
      try {
        const parsed = JSON.parse(extraText);
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          setErr("Extra configuration must be a JSON object.");
          return;
        }
        extraObj = parsed as Record<string, unknown>;
      } catch {
        setErr("Extra configuration is not valid JSON.");
        return;
      }
    }
    if (model.trim()) {
      extraObj.model = model.trim();
    } else {
      delete extraObj.model;
    }
    const extra: unknown = Object.keys(extraObj).length > 0 ? extraObj : null;

    setBusy(true);
    try {
      await onSave({
        id: id.trim(),
        tool,
        base_url: official ? null : baseUrl.trim() || null,
        official,
        key: key.trim() || null,
        protocol: protocol || null,
        extra,
      });
      onClose();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-40 bg-black/45 backdrop-blur-sm flex items-center justify-center p-4"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        className="console-panel shadow-2xl w-[520px] max-w-full max-h-[90vh] flex flex-col overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-5 py-4 border-b border-[var(--border)] flex items-center justify-between">
          <div>
            <h3 className="text-[15px] font-semibold text-[var(--ink-primary)]">
              {editing ? `Edit ${editing.id}` : "Add provider"}
            </h3>
            <p className="text-xs text-[var(--ink-muted)] mt-0.5">
              Target tool: <span className="font-mono">{tool}</span>
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close"
            className="p-1 rounded-md text-[var(--ink-muted)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
          >
            <XIcon size={15} />
          </button>
        </div>

        <div className="p-5 overflow-y-auto space-y-4">
          {!editing && (
            <div>
              <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                Preset template
              </label>
              <select
                className="console-input w-full"
                defaultValue=""
                onChange={(e) =>
                  applyPreset(presets.find((p) => p.id === e.target.value) ?? null)
                }
              >
                <option value="">Start from scratch…</option>
                {presets.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.label}
                    {p.is_official ? " (official)" : ""}
                  </option>
                ))}
              </select>
            </div>
          )}

          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                Name
              </label>
              <input
                className="console-input w-full font-mono"
                value={id}
                disabled={!!editing}
                placeholder="e.g. deepseek"
                onChange={(e) => setId(e.target.value)}
              />
            </div>
            <div>
              <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                Wire protocol
              </label>
              <select
                className="console-input w-full"
                value={protocol}
                onChange={(e) => setProtocol(e.target.value as ProviderProtocol | "")}
              >
                <option value="">Auto-detect</option>
                <option value="chat">chat (OpenAI)</option>
                <option value="messages">messages (Anthropic)</option>
                <option value="responses">responses (Codex)</option>
                <option value="gemini">gemini (Google)</option>
              </select>
            </div>
          </div>

          <div className="console-well p-3 flex items-center justify-between gap-3">
            <div>
              <div className="text-[13px] font-medium text-[var(--ink-primary)]">
                Official login
              </div>
              <div className="text-xs text-[var(--ink-muted)]">
                Use first-party OAuth / subscription; ignores global base URL and model.
              </div>
            </div>
            <Switch
              checked={official}
              onChange={setOfficial}
              ariaLabel="Official login"
            />
          </div>

          <div>
            <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
              Base URL
            </label>
            <input
              className="console-input w-full font-mono"
              value={baseUrl}
              disabled={official}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder="Leave blank to inherit global default"
            />
          </div>

          <div>
            <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
              API key{editing ? " (leave empty to keep existing)" : ""}
            </label>
            <input
              className="console-input w-full font-mono"
              type="password"
              value={key}
              disabled={official}
              placeholder={editing ? "••••••••" : "Stored securely in keychain / vault"}
              onChange={(e) => setKey(e.target.value)}
            />
          </div>

          <div>
            <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
              Default model
            </label>
            <div className="flex gap-2">
              <input
                className="console-input flex-1 font-mono"
                value={model}
                disabled={official}
                onChange={(e) => setModel(e.target.value)}
                placeholder="Blank inherits global default"
              />
              <button
                type="button"
                disabled={official || probing || (!editing && !baseUrl.trim())}
                onClick={probeModels}
                className="btn-secondary whitespace-nowrap"
              >
                <RefreshIcon size={12} className={probing ? "animate-spin" : ""} />
                <span>{probing ? "Probing…" : "Probe models"}</span>
              </button>
            </div>
            {probedModels.length > 0 && (
              <select
                className="console-input w-full font-mono mt-2"
                disabled={official}
                value={probedModels.includes(model) ? model : ""}
                onChange={(e) => {
                  if (e.target.value) setModel(e.target.value);
                }}
              >
                <option value="">
                  Choose from {probedModels.length} probed models…
                </option>
                {probedModels.map((m) => (
                  <option key={m} value={m}>
                    {m}
                  </option>
                ))}
              </select>
            )}
          </div>

          <details className="console-well p-3">
            <summary className="text-xs font-medium text-[var(--ink-secondary)] cursor-pointer select-none">
              Advanced slot overrides (JSON)
            </summary>
            <textarea
              className="console-input w-full font-mono mt-2.5 text-xs"
              rows={3}
              value={extraText}
              onChange={(e) => setExtraText(e.target.value)}
              placeholder='{"model": "..."}'
            />
          </details>

          {err && (
            <div className="text-xs text-red-700 dark:text-red-300 bg-[var(--danger-soft)] border border-red-500/30 rounded-lg px-3 py-2">
              {err}
            </div>
          )}
        </div>

        <div className="px-5 py-3.5 border-t border-[var(--border)] bg-[var(--bg-subtle)]/40 flex justify-end gap-2">
          <button
            type="button"
            className="btn-secondary"
            onClick={onClose}
            disabled={busy}
          >
            Cancel
          </button>
          <button
            type="button"
            className="btn-primary"
            onClick={submit}
            disabled={busy}
          >
            {busy ? "Saving…" : editing ? "Save changes" : "Add provider"}
          </button>
        </div>
      </div>
    </div>
  );
}
