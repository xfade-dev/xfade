import { useCallback, useEffect, useState } from "react";
import { getConfig, setConfig } from "../api";
import type { ConfigDto, TrustState } from "../types";
import SecurityDoctorPanel from "../components/SecurityDoctorPanel";
import { useToast } from "../components/Toast";

export type SettingsTab = "general" | "security";

const EMPTY: ConfigDto = {
  secrets: "keyring",
  base_url: null,
  model: null,
  api: null,
  api_key: null,
  keychain_allow_all: true,
  require_client_token: false,
  ttft_timeout_secs: null,
  idle_timeout_secs: null,
};

const API_CHOICES = ["openai-completions", "anthropic-messages"];

interface FieldProps {
  label: string;
  value: string;
  placeholder?: string;
  onChange: (v: string) => void;
}

function Field({ label, value, placeholder, onChange }: FieldProps) {
  return (
    <label className="block">
      <span className="text-sm text-gray-600">{label}</span>
      <input
        type="text"
        value={value}
        placeholder={placeholder}
        onChange={(e) => onChange(e.target.value)}
        className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm focus:border-gray-500 focus:outline-none"
      />
    </label>
  );
}

export default function SettingsPage({
  initialTab = "general",
  onTrustChange,
}: {
  initialTab?: SettingsTab;
  onTrustChange?: (trust?: TrustState) => void;
}) {
  const { showToast } = useToast();
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [cfg, setCfg] = useState<ConfigDto>(EMPTY);
  const [ttftInput, setTtftInput] = useState("");
  const [idleInput, setIdleInput] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  const applyLoadedConfig = useCallback((loaded: ConfigDto) => {
    setCfg(loaded);
    setTtftInput(loaded.ttft_timeout_secs != null ? String(loaded.ttft_timeout_secs) : "");
    setIdleInput(loaded.idle_timeout_secs != null ? String(loaded.idle_timeout_secs) : "");
  }, []);

  const refresh = useCallback(() => {
    setLoading(true);
    getConfig()
      .then(applyLoadedConfig)
      .catch((e) => showToast(String(e), "error"))
      .finally(() => setLoading(false));
  }, [applyLoadedConfig, showToast]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const parseTimeoutField = (raw: string, label: string): number | null | "invalid" => {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    if (!/^\d+$/.test(trimmed)) {
      showToast(`${label} must be a positive integer (seconds)`, "error");
      return "invalid";
    }
    const n = Number(trimmed);
    if (!Number.isSafeInteger(n) || n < 1) {
      showToast(`${label} must be >= 1 second`, "error");
      return "invalid";
    }
    return n;
  };

  const onSave = async () => {
    const ttft = parseTimeoutField(ttftInput, "TTFT timeout");
    if (ttft === "invalid") return;
    const idle = parseTimeoutField(idleInput, "Stream idle timeout");
    if (idle === "invalid") return;

    setSaving(true);
    try {
      const updated = await setConfig({
        secrets: cfg.secrets,
        base_url: cfg.base_url ?? "",
        model: cfg.model ?? "",
        api: cfg.api ?? "",
        api_key: apiKey.trim() || null,
        keychain_allow_all: cfg.keychain_allow_all,
        require_client_token: cfg.require_client_token,
        ttft_timeout_secs: ttft,
        idle_timeout_secs: idle,
      });
      applyLoadedConfig(updated);
      setApiKey("");
      showToast("Saved", "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSaving(false);
    }
  };

  const currentApi = cfg.api ?? "";
  const hasCustomApi = currentApi !== "" && !API_CHOICES.includes(currentApi);

  return (
    <div className="max-w-2xl space-y-4">
      <div className="flex items-center justify-between">
        <div className="flex gap-2">
          <button
            onClick={() => setTab("general")}
            className={`px-3 py-1.5 rounded text-sm ${
              tab === "general" ? "bg-gray-900 text-white" : "bg-white border"
            }`}
          >
            General
          </button>
          <button
            onClick={() => setTab("security")}
            className={`px-3 py-1.5 rounded text-sm ${
              tab === "security" ? "bg-gray-900 text-white" : "bg-white border"
            }`}
          >
            Security
          </button>
        </div>
        {tab === "general" && (
          <button
            className="px-3 py-1.5 text-sm rounded bg-gray-900 text-white disabled:opacity-40"
            disabled={saving || loading}
            onClick={onSave}
          >
            {saving ? "Saving…" : "Save"}
          </button>
        )}
      </div>

      {tab === "security" ? (
        <SecurityDoctorPanel onTrustChange={onTrustChange} />
      ) : loading ? (
        <div className="text-gray-400 text-sm">Loading…</div>
      ) : (
        <div className="border rounded p-4 bg-white space-y-4">
          <p className="text-xs text-gray-400">
            Shared defaults applied to every tool when a provider omits its own value.
            Changing the secrets backend takes effect on next start.
          </p>

          <label className="block">
            <span className="text-sm text-gray-600">Secret storage backend</span>
            <select
              value={cfg.secrets}
              onChange={(e) => setCfg({ ...cfg, secrets: e.target.value })}
              className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm focus:border-gray-500 focus:outline-none"
            >
              <option value="keyring">keyring (system keychain)</option>
              <option value="file">file (secrets.json, 0600)</option>
            </select>
          </label>

          {cfg.secrets === "keyring" && (
            <label className="flex items-start gap-2.5 text-sm text-gray-700 bg-gray-50 border rounded p-3">
              <input
                type="checkbox"
                className="mt-0.5"
                checked={cfg.keychain_allow_all}
                onChange={(e) =>
                  setCfg({ ...cfg, keychain_allow_all: e.target.checked })
                }
              />
              <div>
                <div className="font-medium">
                  Allow all local apps to read Keychain entries (macOS)
                </div>
                <div className="text-xs text-gray-500 mt-0.5">
                  Avoids repeated macOS Keychain authorization prompts when Homebrew or
                  GUI upgrades replace the binary signature.
                </div>
              </div>
            </label>
          )}

          <label className="flex items-start gap-2.5 text-sm text-gray-700 bg-gray-50 border rounded p-3">
            <input
              type="checkbox"
              className="mt-0.5"
              checked={cfg.require_client_token}
              onChange={(e) =>
                setCfg({ ...cfg, require_client_token: e.target.checked })
              }
            />
            <div>
              <div className="font-medium">
                Require local client token for loopback proxy requests
              </div>
              <div className="text-xs text-gray-500 mt-0.5">
                Rejects unauthenticated localhost requests without a valid{" "}
                <code>xfade-local-*</code> token (restart proxy to apply).
              </div>
            </div>
          </label>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="text-sm text-gray-600">TTFT timeout (seconds)</span>
              <input
                type="number"
                min={1}
                value={ttftInput}
                placeholder="90 (default)"
                onChange={(e) => setTtftInput(e.target.value)}
                className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm font-mono focus:border-gray-500 focus:outline-none"
              />
              <span className="text-[11px] text-gray-400">
                Time to first token; blank = 90s default (restart proxy to apply).
              </span>
            </label>
            <label className="block">
              <span className="text-sm text-gray-600">Stream idle timeout (seconds)</span>
              <input
                type="number"
                min={1}
                value={idleInput}
                placeholder="60 (default)"
                onChange={(e) => setIdleInput(e.target.value)}
                className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm font-mono focus:border-gray-500 focus:outline-none"
              />
              <span className="text-[11px] text-gray-400">
                Max gap between stream chunks; blank = 60s default (restart proxy to apply).
              </span>
            </label>
          </div>

          <Field
            label="Base URL"
            value={cfg.base_url ?? ""}
            placeholder="http://your-gateway:3000"
            onChange={(v) => setCfg({ ...cfg, base_url: v })}
          />
          <Field
            label="Model"
            value={cfg.model ?? ""}
            placeholder="glm-5-2-260617"
            onChange={(v) => setCfg({ ...cfg, model: v })}
          />

          <label className="block">
            <span className="text-sm text-gray-600">
              API (Pi / Oh My Pi wire protocol)
            </span>
            <select
              value={currentApi}
              onChange={(e) => setCfg({ ...cfg, api: e.target.value })}
              className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm focus:border-gray-500 focus:outline-none"
            >
              <option value="">(default)</option>
              {API_CHOICES.map((choice) => (
                <option key={choice} value={choice}>
                  {choice}
                </option>
              ))}
              {hasCustomApi && <option value={currentApi}>{currentApi}</option>}
            </select>
          </label>

          <label className="block">
            <span className="text-sm text-gray-600">
              Global API key {cfg.api_key ? `(set: ${cfg.api_key})` : "(unset)"}
            </span>
            <input
              type="password"
              value={apiKey}
              placeholder="leave empty to keep unchanged"
              onChange={(e) => setApiKey(e.target.value)}
              className="mt-1 block w-full rounded border border-gray-300 px-3 py-2 text-sm focus:border-gray-500 focus:outline-none"
            />
          </label>
        </div>
      )}

    </div>
  );
}
