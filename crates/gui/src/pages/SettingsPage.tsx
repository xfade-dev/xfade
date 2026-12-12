import { useCallback, useEffect, useState } from "react";
import { getConfig, setConfig } from "../api";
import type { ConfigDto, TrustState } from "../types";
import SecurityDoctorPanel from "../components/SecurityDoctorPanel";
import { useToast } from "../components/Toast";
import { SegmentedControl, Switch } from "../components/ui";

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
    setTtftInput(
      loaded.ttft_timeout_secs != null ? String(loaded.ttft_timeout_secs) : ""
    );
    setIdleInput(
      loaded.idle_timeout_secs != null ? String(loaded.idle_timeout_secs) : ""
    );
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

  const parseTimeoutField = (
    raw: string,
    label: string
  ): number | null | "invalid" => {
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
      showToast("Settings saved", "success");
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setSaving(false);
    }
  };

  const currentApi = cfg.api ?? "";
  const hasCustomApi = currentApi !== "" && !API_CHOICES.includes(currentApi);

  return (
    <div className="max-w-3xl space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
            Settings
          </h1>
          <p className="text-[13px] text-[var(--ink-muted)] mt-0.5">
            Shared defaults, secret storage, proxy timeouts, and security posture audit.
          </p>
        </div>

        <div className="flex items-center gap-2.5">
          <SegmentedControl
            value={tab}
            onChange={setTab}
            options={[
              { value: "general" as const, label: "General" },
              { value: "security" as const, label: "Security audit" },
            ]}
          />
          {tab === "general" && (
            <button
              type="button"
              className="btn-primary"
              disabled={saving || loading}
              onClick={onSave}
            >
              {saving ? "Saving…" : "Save changes"}
            </button>
          )}
        </div>
      </div>

      {tab === "security" ? (
        <SecurityDoctorPanel onTrustChange={onTrustChange} />
      ) : loading ? (
        <div className="console-panel p-8 text-center text-sm text-[var(--ink-muted)]">
          Loading configuration…
        </div>
      ) : (
        <div className="space-y-4">
          {/* Section 1: Secrets & local proxy auth */}
          <div className="console-panel p-5 space-y-4">
            <div>
              <h2 className="text-[14px] font-semibold text-[var(--ink-primary)]">
                Secrets & access control
              </h2>
              <p className="text-xs text-[var(--ink-muted)] mt-0.5">
                Changing the secrets backend takes effect on next start.
              </p>
            </div>

            <div>
              <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                Secret storage backend
              </label>
              <select
                value={cfg.secrets}
                onChange={(e) => setCfg({ ...cfg, secrets: e.target.value })}
                className="console-input w-full"
              >
                <option value="keyring">keyring (system keychain)</option>
                <option value="file">file (secrets.json, 0600)</option>
              </select>
            </div>

            {cfg.secrets === "keyring" && (
              <div className="console-well p-3.5 flex items-start justify-between gap-4">
                <div>
                  <div className="text-[13px] font-medium text-[var(--ink-primary)]">
                    Allow all local apps to read Keychain entries (macOS)
                  </div>
                  <div className="text-xs text-[var(--ink-muted)] mt-0.5">
                    Avoids repeated macOS Keychain prompts when Homebrew or Xfade upgrades replace the binary signature.
                  </div>
                </div>
                <Switch
                  checked={cfg.keychain_allow_all}
                  ariaLabel="Allow all local apps to read Keychain entries"
                  onChange={(next) => setCfg({ ...cfg, keychain_allow_all: next })}
                />
              </div>
            )}

            <div className="console-well p-3.5 flex items-start justify-between gap-4">
              <div>
                <div className="text-[13px] font-medium text-[var(--ink-primary)]">
                  Require local client token for loopback proxy requests
                </div>
                <div className="text-xs text-[var(--ink-muted)] mt-0.5">
                  Rejects unauthenticated localhost requests without a valid{" "}
                  <code className="font-mono">xfade-local-*</code> token (restart proxy to apply).
                </div>
              </div>
              <Switch
                checked={cfg.require_client_token}
                ariaLabel="Require local client token"
                onChange={(next) => setCfg({ ...cfg, require_client_token: next })}
              />
            </div>
          </div>

          {/* Section 2: Proxy timeouts */}
          <div className="console-panel p-5 space-y-3.5">
            <div>
              <h2 className="text-[14px] font-semibold text-[var(--ink-primary)]">
                Proxy timeouts
              </h2>
              <p className="text-xs text-[var(--ink-muted)] mt-0.5">
                Restart the local proxy after updating timeout ceilings.
              </p>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  TTFT timeout (seconds)
                </label>
                <input
                  type="number"
                  min={1}
                  value={ttftInput}
                  placeholder="90 (default)"
                  onChange={(e) => setTtftInput(e.target.value)}
                  className="console-input w-full font-mono tabular-nums"
                />
                <span className="block text-[11px] text-[var(--ink-muted)] mt-1">
                  Time to first token; blank uses 90s default.
                </span>
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Stream idle timeout (seconds)
                </label>
                <input
                  type="number"
                  min={1}
                  value={idleInput}
                  placeholder="60 (default)"
                  onChange={(e) => setIdleInput(e.target.value)}
                  className="console-input w-full font-mono tabular-nums"
                />
                <span className="block text-[11px] text-[var(--ink-muted)] mt-1">
                  Max gap between SSE chunks; blank uses 60s default.
                </span>
              </div>
            </div>
          </div>

          {/* Section 3: Global provider defaults */}
          <div className="console-panel p-5 space-y-3.5">
            <div>
              <h2 className="text-[14px] font-semibold text-[var(--ink-primary)]">
                Global provider defaults
              </h2>
              <p className="text-xs text-[var(--ink-muted)] mt-0.5">
                Fallback values applied when an individual provider omits its own setting.
              </p>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Base URL
                </label>
                <input
                  type="text"
                  value={cfg.base_url ?? ""}
                  placeholder="http://your-gateway:3000"
                  onChange={(e) => setCfg({ ...cfg, base_url: e.target.value })}
                  className="console-input w-full font-mono"
                />
              </div>

              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Default model
                </label>
                <input
                  type="text"
                  value={cfg.model ?? ""}
                  placeholder="glm-5-2-260617"
                  onChange={(e) => setCfg({ ...cfg, model: e.target.value })}
                  className="console-input w-full font-mono"
                />
              </div>

              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  API (Pi / Oh My Pi wire protocol)
                </label>
                <select
                  value={currentApi}
                  onChange={(e) => setCfg({ ...cfg, api: e.target.value })}
                  className="console-input w-full"
                >
                  <option value="">(default)</option>
                  {API_CHOICES.map((choice) => (
                    <option key={choice} value={choice}>
                      {choice}
                    </option>
                  ))}
                  {hasCustomApi && <option value={currentApi}>{currentApi}</option>}
                </select>
              </div>

              <div>
                <label className="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Global API key {cfg.api_key ? `(${cfg.api_key})` : "(unset)"}
                </label>
                <input
                  type="password"
                  value={apiKey}
                  placeholder="Leave blank to keep unchanged"
                  onChange={(e) => setApiKey(e.target.value)}
                  className="console-input w-full font-mono"
                />
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
