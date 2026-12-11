import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  Ban,
  BrainCircuit,
  FileWarning,
  ListOrdered,
  LockKeyhole,
  Microscope,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import type {
  AiDiagnosis,
  AiStatus,
  ConflictInfo,
  DeepScanRef,
  Snapshot,
} from "../types";
import { api } from "../lib/api";
import { t } from "../i18n";
import { Badge, ConfirmDialog, Modal, Spinner } from "./ui";

interface Group {
  target: string;
  pending: boolean;
  conflicts: ConflictInfo[];
}

/** 一组冲突的深度扫描状态（key = target|pending）。 */
interface DeepScanState {
  busy: boolean;
  scanned: boolean;
  overlap: string[];
  truncated: boolean;
  totalOverlap: number;
  compared: number;
  errors: string[];
}

const DEEPSCAN_DISPLAY_LIMIT = 8;

function groupConflicts(conflicts: ConflictInfo[]): Group[] {
  const groups = new Map<string, Group>();
  for (const conflict of conflicts) {
    const key = `${conflict.target.toLowerCase()}|${conflict.pending ? "pending" : "live"}`;
    const group = groups.get(key) ?? {
      target: conflict.target,
      pending: conflict.pending,
      conflicts: [],
    };
    const duplicate = group.conflicts.some(
      (item) => item.modId === conflict.modId && item.otherModId === conflict.otherModId,
    );
    if (!duplicate) group.conflicts.push(conflict);
    groups.set(key, group);
  }
  return [...groups.values()].sort(
    (a, b) => Number(a.pending) - Number(b.pending) || a.target.localeCompare(b.target),
  );
}

export function ConflictCenter({
  open,
  conflicts,
  snapshot,
  busyId,
  onClose,
  onDisable,
  onOpenMod,
  onOpenLoadOrder,
  onOpenDiagnostics,
  onError,
}: {
  open: boolean;
  conflicts: ConflictInfo[];
  snapshot: Snapshot;
  busyId: string | null;
  onClose: () => void;
  onDisable: (modId: string) => void;
  onOpenMod: (modId: string) => void;
  onOpenLoadOrder: () => void;
  onOpenDiagnostics: () => void;
  onError: (error: unknown, title?: string) => void;
}) {
  const groups = useMemo(() => groupConflicts(conflicts), [conflicts]);
  const targets = new Set(conflicts.map((conflict) => conflict.target.toLowerCase())).size;
  const pending = groups.filter((group) => group.pending).length;
  const live = groups.length - pending;

  const [deepScans, setDeepScans] = useState<Record<string, DeepScanState>>({});
  /** 待确认的禁用目标：用户确认前不真正改动任何模组的启用状态。 */
  const [pendingDisable, setPendingDisable] = useState<{ id: string; name: string } | null>(null);

  useEffect(() => {
    if (!open) setPendingDisable(null);
  }, [open]);

  /**
   * 资源级深度扫描：同名 .archive 内部到底改了同一批资源没有。
   * 路径解析在 Rust（safe_join），前端只拿结果画状态。
   */
  const runDeepScan = async (group: Group) => {
    const key = `${group.target.toLowerCase()}|${group.pending ? "pending" : "live"}`;
    const modIds = new Set(group.conflicts.flatMap((conflict) => [conflict.modId, conflict.otherModId]));
    const refs: DeepScanRef[] = [...modIds].map((modId) => ({
      modId: modId ?? null, target: group.target,
    }));
    setDeepScans((current) => ({
      ...current,
      [key]: {
        busy: true,
        scanned: false,
        overlap: [],
        truncated: false,
        totalOverlap: 0,
        compared: 0,
        errors: [],
      },
    }));
    try {
      const paths = await api.resolveDeepScanPaths(refs);
      const errors: string[] = [];
      const existing = new Map<string, string>();
      paths.forEach((path, index) => {
        if (path) existing.set(path.replaceAll("\\", "/").toLowerCase(), path);
        else errors.push(t("conflict.archiveNotFound", {
          modId: refs[index].modId ?? t("conflict.unmanagedDir"),
        }));
      });
      const results = existing.size >= 2
        ? (await api.scanArchiveDeep([...existing.values()])).results
        : [];
      const occurrences = new Map<string, number>();
      let compared = 0;
      for (const result of results) {
        if (result.error?.code) {
          errors.push(result.error.message);
        } else if (result.resources) {
          compared += 1;
          for (const resource of new Set(result.resources)) {
            occurrences.set(resource, (occurrences.get(resource) ?? 0) + 1);
          }
        }
      }
      const matches = [...occurrences].filter(([, count]) => count >= 2).map(([name]) => name);
      const truncated = results.some((result) => result.truncated);
      const totalOverlap = matches.length;
      const overlap = matches.slice(0, DEEPSCAN_DISPLAY_LIMIT);
      setDeepScans((current) => ({
        ...current,
        [key]: { busy: false, scanned: true, overlap, truncated, totalOverlap, compared, errors },
      }));
    } catch (error) {
      // WOLVENKIT_NOT_CONFIGURED 等整体性错误直接走全局错误提示。
      onError(error, t("conflict.deepScanFailed"));
      setDeepScans((current) => {
        const next = { ...current };
        delete next[key];
        return next;
      });
    }
  };

  const dialog = (
    <Modal
      open={open}
      title={targets > 0 ? t("conflict.titleCount", { count: targets }) : t("conflict.title")}
      onClose={onClose}
      width={760}
      footer={
        <>
          <button className="btn btn-ghost" onClick={onOpenDiagnostics}>
            <FileWarning size={14} /> {t("sidebar.diagnostics")}
          </button>
          <button className="btn btn-ghost" onClick={onOpenLoadOrder} disabled={live === 0}>
            <ListOrdered size={14} /> {t("sidebar.loadOrder")}
          </button>
          <button className="btn btn-primary" onClick={onClose}>
            {t("common.close")}
          </button>
        </>
      }
    >
      <div className="conflict-center-summary">
        <div>
          <span>{t("conflict.targets")}</span>
          <strong>{targets}</strong>
        </div>
        <div className={live > 0 ? "danger" : ""}>
          <span>{t("conflict.liveConflicts")}</span>
          <strong>{live}</strong>
        </div>
        <div className={pending > 0 ? "warn" : ""}>
          <span>{t("conflict.pendingConflicts")}</span>
          <strong>{pending}</strong>
        </div>
      </div>

      {groups.length === 0 ? (
        <div className="conflict-center-empty">
          <ShieldAlert size={22} />
          <strong>{t("conflict.empty")}</strong>
          <span>{t("conflict.emptyDetail")}</span>
        </div>
      ) : (
        <div className="conflict-center-list">
          {groups.map((group) => {
            const key = `${group.target.toLowerCase()}|${group.pending ? "pending" : "live"}`;
            const scan = deepScans[key];
            const filename = group.target.split(/[\\/]/).pop() || group.target;
            return (
              <div key={key} className={`conflict-group ${group.pending ? "pending" : "live"}`}>
                <div className="conflict-group-head">
                  <code>{filename}</code>
                  <Badge tone={group.pending ? "yellow" : "red"}>
                    {group.pending ? t("conflict.badgePending") : t("conflict.badgeLive")}
                  </Badge>
                </div>
                {group.conflicts.map((conflict) => {
                  const candidate = snapshot.state.mods.find((mod) => mod.id === conflict.modId);
                  const other = snapshot.state.mods.find((mod) => mod.id === conflict.otherModId);
                  const peers = [
                    { entry: candidate, name: candidate?.name || conflict.modName || t("conflict.unknownMod") },
                    { entry: other, name: other?.name || conflict.otherModName || t("conflict.unmanagedFile") },
                  ];
                  return (
                    <div key={`${conflict.modId}-${conflict.otherModId ?? "unmanaged"}`} className="conflict-pair">
                      {peers.map(({ entry, name }, index) => (
                        <div key={index} className="conflict-peer">
                          <div className="conflict-peer-copy">
                            {entry ? (
                              <button type="button" className="link-btn conflict-peer-name" onClick={() => onOpenMod(entry.id)}>
                                {name}
                              </button>
                            ) : <strong>{name}</strong>}
                            <span>{entry
                              ? t(entry.enabled ? "conflict.claimDeployed" : "conflict.staged")
                              : t("conflict.manualUnmanaged")}</span>
                          </div>
                          {entry?.enabled ? (
                            <button
                              className="btn btn-ghost btn-sm danger-text"
                              onClick={() => setPendingDisable({ id: entry.id, name })}
                              disabled={busyId === entry.id}
                              title={t("conflict.disableTitle")}
                              aria-label={t("conflict.disableMod", { name })}
                            >
                              {busyId === entry.id ? <Spinner size={12} /> : <Ban size={12} />}
                              {t("conflict.disableShort")}
                            </button>
                          ) : null}
                        </div>
                      ))}
                    </div>
                  );
                })}
                <details className="conflict-details">
                  <summary>{t("conflict.fileDetails")}</summary>
                  <code>{group.target}</code>
                  <p>{t(group.pending ? "conflict.pendingNote" : "conflict.liveNote")}</p>
                  {group.target.toLowerCase().endsWith(".archive") ? (
                    <button
                      className="btn btn-ghost btn-sm"
                      onClick={() => void runDeepScan(group)}
                      disabled={scan?.busy ?? false}
                      title={t("conflict.deepScanTitle")}
                    >
                      {scan?.busy ? <Spinner size={12} /> : <Microscope size={12} />}
                      {scan?.busy ? t("conflict.scanning") : t("conflict.deepScan")}
                    </button>
                  ) : null}
                  {scan?.scanned ? (
                    <div className="conflict-deepscan-result" role="status">
                      {scan.overlap.length > 0 ? (
                        <>
                          <p className="conflict-deepscan-hit">
                            <AlertTriangle size={13} />
                            {t("conflict.overlapBody", {
                              count: scan.totalOverlap,
                              truncated: scan.truncated ? t("conflict.truncatedNote") : "",
                            })}
                          </p>
                          <ul>
                            {scan.overlap.map((resource) => <li key={resource}><code>{resource}</code></li>)}
                          </ul>
                          {scan.totalOverlap > scan.overlap.length ? (
                            <small>{t("conflict.moreResources", { count: scan.totalOverlap - scan.overlap.length })}</small>
                          ) : null}
                        </>
                      ) : scan.compared < 2 || scan.errors.length > 0 || scan.truncated ? (
                        <p>{t("conflict.scanInconclusive")}</p>
                      ) : <p>{t("conflict.clean")}</p>}
                      {scan.errors.map((message, index) => <p key={index} className="conflict-deepscan-errors">{message}</p>)}
                    </div>
                  ) : null}
                </details>
              </div>
            );
          })}
        </div>
      )}

      {open && groups.length > 0 ? (
        <details className="conflict-ai-details">
          <summary><BrainCircuit size={15} /> {t("conflict.aiTitle")}</summary>
          <ConflictAiAdvice open={open} onOpenDiagnostics={onOpenDiagnostics} onError={onError} />
        </details>
      ) : null}
    </Modal>
  );

  return (
    <>
      {dialog}
      <ConfirmDialog
        open={pendingDisable !== null}
        title={t("conflict.disableConfirmTitle")}
        detail={t("conflict.disableConfirmDetail", { name: pendingDisable?.name ?? "" })}
        confirmLabel={t("conflict.disableConfirmAction")}
        danger
        onConfirm={() => {
          if (pendingDisable) onDisable(pendingDisable.id);
          setPendingDisable(null);
        }}
        onClose={() => setPendingDisable(null)}
      />
    </>
  );
}

function ConflictAiAdvice({
  open,
  onOpenDiagnostics,
  onError,
}: {
  open: boolean;
  onOpenDiagnostics: () => void;
  onError: (error: unknown, title?: string) => void;
}) {
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [consent, setConsent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<AiDiagnosis | null>(null);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    void (async () => {
      try {
        const next = await api.aiStatus();
        if (!cancelled) setStatus(next);
      } catch (error) {
        if (!cancelled) onError(error, t("conflict.aiStatusFailed"));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [open, onError]);

  useEffect(() => {
    if (!open) {
      setConsent(false);
      setResult(null);
    }
  }, [open]);

  const analyze = async () => {
    if (!consent) return;
    setBusy(true);
    try {
      setResult(await api.aiDiagnose(false, true, "conflicts"));
    } catch (error) {
      onError(error, t("conflict.aiAnalyzeFailed"));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="conflict-ai">
      <div className="conflict-ai-head">
        <div>
          <h3><BrainCircuit size={15} /> {t("conflict.aiTitle")}</h3>
        </div>
        <Badge tone={status?.configured ? "cyan" : "muted"}>
          {status?.configured ? status.model : t("conflict.aiNotConfigured")}
        </Badge>
      </div>

      {status && !status.configured ? (
        <div className="conflict-ai-empty">
          <LockKeyhole size={14} />
          <span>{t("conflict.aiNeedKey")}</span>
          <button className="link-btn" onClick={onOpenDiagnostics}>
            {t("conflict.aiGoConfigure")} <ArrowRight size={11} />
          </button>
        </div>
      ) : (
        <>
          <p className="conflict-ai-copy">{t("conflict.aiCopy")}</p>
          <div className="conflict-ai-run">
            <label>
              <input
                type="checkbox"
                checked={consent}
                onChange={(event) => setConsent(event.target.checked)}
              />
              <span>{t("conflict.aiConsent")}</span>
            </label>
            <button
              className="btn btn-primary btn-sm"
              onClick={() => void analyze()}
              disabled={!consent || busy || !status?.configured}
            >
              {busy ? <Spinner size={12} /> : <Sparkles size={12} />}
              {busy
                ? t("conflict.aiAnalyzing")
                : result
                  ? t("conflict.aiReanalyze")
                  : t("conflict.aiAnalyze")}
            </button>
          </div>
          {result ? (
            <div className="conflict-ai-result">
              <div className="conflict-ai-verdict">
                <Badge tone={result.confidence === "low" ? "red" : "green"}>
                  {result.confidence === "high"
                    ? t("conflict.confidenceHigh")
                    : result.confidence === "low"
                      ? t("conflict.confidenceLow")
                      : t("conflict.confidenceMid")}
                </Badge>
                <strong>{result.summary}</strong>
              </div>
              <p>{result.likelyCause}</p>
              {result.fixSteps.length > 0 ? (
                <ol>
                  {result.fixSteps.slice(0, 3).map((step) => (
                    <li key={step}>{step}</li>
                  ))}
                </ol>
              ) : null}
              <span className="conflict-ai-foot">
                {t("conflict.aiFoot", {
                  model: result.model,
                  chars: result.sentChars.toLocaleString(),
                  redactions: result.redactions,
                })}
              </span>
            </div>
          ) : (
            <div className="conflict-ai-idle">
              <AlertTriangle size={13} />
              <span>{t("conflict.aiHint")}</span>
            </div>
          )}
        </>
      )}
    </section>
  );
}
