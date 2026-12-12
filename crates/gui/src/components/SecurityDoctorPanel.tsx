import { useCallback, useEffect, useState } from "react";
import { securityDoctor, securityDoctorFix } from "../api";
import type { CheckStatus, SecurityDoctorReport, TrustState } from "../types";
import { useConfirm } from "./ConfirmDialog";
import { useToast } from "./Toast";
import {
  AlertTriangleIcon,
  CheckIcon,
  RefreshIcon,
  ShieldIcon,
  XIcon,
} from "./Icons";
import { Badge, StatusDot } from "./ui";

const TRUST_TONE: Record<TrustState, "green" | "amber" | "red"> = {
  Guarded: "green",
  Direct: "amber",
  Exposed: "red",
};

const TRUST_DESC: Record<TrustState, string> = {
  Guarded: "Tool credentials stay isolated behind the local proxy and restrictive permissions.",
  Direct: "One or more tools connect directly to upstream providers without local proxy mediation.",
  Exposed: "Exposed secrets or insecure file permissions were detected. Apply fixes immediately.",
};

function CheckBadge({ status }: { status: CheckStatus }) {
  if (status === "Pass") {
    return (
      <span className="w-5 h-5 rounded-full bg-[var(--success-soft)] text-emerald-600 dark:text-emerald-400 flex items-center justify-center shrink-0 mt-0.5">
        <CheckIcon size={12} />
      </span>
    );
  }
  if (status === "Warn") {
    return (
      <span className="w-5 h-5 rounded-full bg-[var(--warning-soft)] text-amber-600 dark:text-amber-400 flex items-center justify-center shrink-0 mt-0.5">
        <AlertTriangleIcon size={12} />
      </span>
    );
  }
  return (
    <span className="w-5 h-5 rounded-full bg-[var(--danger-soft)] text-red-600 dark:text-red-400 flex items-center justify-center shrink-0 mt-0.5">
      <XIcon size={12} />
    </span>
  );
}

export default function SecurityDoctorPanel({
  onTrustChange,
}: {
  onTrustChange?: (trust?: TrustState) => void;
}) {
  const { showToast } = useToast();
  const confirm = useConfirm();
  const [report, setReport] = useState<SecurityDoctorReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [fixing, setFixing] = useState(false);
  const [actions, setActions] = useState<string[]>([]);

  const runCheck = useCallback(() => {
    setLoading(true);
    securityDoctor()
      .then((r) => {
        setReport(r);
        onTrustChange?.(r.overall_trust);
      })
      .catch((e) => showToast(String(e), "error"))
      .finally(() => setLoading(false));
  }, [onTrustChange, showToast]);

  useEffect(() => {
    runCheck();
  }, [runCheck]);

  const runFix = async () => {
    const ok = await confirm({
      title: "Apply automatic security fixes?",
      message:
        "This tightens file permissions, migrates exposed tool configs to the local gateway, and refreshes macOS Keychain ACLs (which may prompt for authorization on legacy items).",
      confirmLabel: "Fix issues",
    });
    if (!ok) return;
    setFixing(true);
    try {
      const log = await securityDoctorFix();
      setActions(log);
      showToast(
        log.length > 0 ? `Applied ${log.length} fix(es)` : "No changes needed",
        "success"
      );
      runCheck();
    } catch (e) {
      showToast(String(e), "error");
    } finally {
      setFixing(false);
    }
  };

  const hasFixable = report?.checks.some((c) => c.fixable) ?? false;

  return (
    <div className="space-y-4">
      {/* Trust posture summary banner */}
      <div className="console-panel p-5">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="flex items-start gap-3">
            <div className="w-9 h-9 rounded-lg bg-[var(--bg-subtle)] border border-[var(--border)] flex items-center justify-center shrink-0 text-[var(--accent-ink)]">
              <ShieldIcon size={18} />
            </div>
            <div>
              <div className="flex items-center gap-2.5">
                <h2 className="text-[15px] font-semibold text-[var(--ink-primary)]">
                  Security Doctor
                </h2>
                {report && (
                  <Badge tone={TRUST_TONE[report.overall_trust]}>
                    <StatusDot tone={TRUST_TONE[report.overall_trust]} />
                    <span>{report.overall_trust.toUpperCase()}</span>
                  </Badge>
                )}
              </div>
              <p className="text-xs text-[var(--ink-muted)] mt-1 max-w-lg">
                {report
                  ? TRUST_DESC[report.overall_trust]
                  : "Running security audit across local configs, secrets, and proxy policies…"}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              className="btn-secondary"
              disabled={loading || fixing}
              onClick={runCheck}
            >
              <RefreshIcon size={13} className={loading ? "animate-spin" : ""} />
              <span>{loading ? "Checking…" : "Re-check"}</span>
            </button>
            <button
              type="button"
              className="btn-primary"
              disabled={!hasFixable || fixing || loading}
              onClick={runFix}
            >
              {fixing ? "Fixing…" : "Fix issues"}
            </button>
          </div>
        </div>

        {report && report.tool_trust.length > 0 && (
          <div className="mt-4 pt-4 border-t border-[var(--border)]">
            <div className="text-[11px] font-medium uppercase tracking-wider text-[var(--ink-muted)] mb-2">
              Tool trust posture
            </div>
            <div className="flex flex-wrap gap-2">
              {report.tool_trust.map((t) => (
                <Badge key={t.tool} tone={TRUST_TONE[t.trust]} mono>
                  <StatusDot tone={TRUST_TONE[t.trust]} />
                  <span title={t.summary}>
                    {t.tool}: {t.trust.toUpperCase()}
                  </span>
                </Badge>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Audit checks */}
      {report && (
        <div className="console-panel overflow-hidden">
          <div className="px-4 py-3 border-b border-[var(--border)] flex items-center justify-between">
            <h3 className="text-[13px] font-semibold text-[var(--ink-primary)]">
              Audit checks
            </h3>
            <Badge mono tone="neutral">
              {report.checks.length} checks
            </Badge>
          </div>
          <ul className="divide-y divide-[var(--border)]">
            {report.checks.map((c, idx) => (
              <li key={`${c.name}-${idx}`} className="px-4 py-3 flex items-start gap-3">
                <CheckBadge status={c.status} />
                <div className="flex-1 min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="text-[13px] font-medium text-[var(--ink-primary)]">
                      {c.name}
                    </span>
                    {c.fixable && <Badge tone="accent">Fixable</Badge>}
                  </div>
                  <div className="text-xs text-[var(--ink-muted)] mt-0.5 break-words">
                    {c.details}
                  </div>
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}

      {actions.length > 0 && (
        <div className="console-panel p-4">
          <div className="text-xs font-medium text-[var(--ink-secondary)] mb-2">
            Remediation log
          </div>
          <ul className="text-xs font-mono space-y-1 text-[var(--ink-secondary)]">
            {actions.map((a, i) => (
              <li key={i}>• {a}</li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
