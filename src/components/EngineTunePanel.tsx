import { useEffect, useState } from "react";
import { CheckCircle2, Cpu, ExternalLink, Gauge, Info, RotateCcw, Trash2, TriangleAlert } from "lucide-react";
import { api } from "../lib/api";
import { t } from "../i18n";
import type { EngineTuneView, SystemPerfView } from "../types";
import { Spinner } from "./ui";

/** C+D：引擎流送/内存配置 + 通用系统性能检测。不碰画质。 */
export function EngineTunePanel({ onError }: { onError: (error: unknown, title: string) => void }) {
  const [tune, setTune] = useState<EngineTuneView | null>(null);
  const [sys, setSys] = useState<SystemPerfView | null>(null);
  const [busy, setBusy] = useState<"apply" | "remove" | null>(null);
  const [open, setOpen] = useState(true);
  const [showRaw, setShowRaw] = useState(false);

  const load = async () => {
    try {
      const [nextTune, nextSys] = await Promise.all([api.getEngineTune(), api.getSystemPerf()]);
      setTune(nextTune);
      setSys(nextSys);
    } catch (error) {
      onError(error, t("engineTune.loadFailed"));
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const apply = async () => {
    setBusy("apply");
    try {
      setTune(await api.applyEngineTune());
    } catch (error) {
      onError(error, t("engineTune.applyFailed"));
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    setBusy("remove");
    try {
      setTune(await api.removeEngineTune());
    } catch (error) {
      onError(error, t("engineTune.removeFailed"));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className={`panel panel-collapsible engine-tune-panel ${open ? "" : "is-collapsed"}`}>
      <div className="panel-head">
        <div>
          <div className="panel-eyebrow">// ENGINE TUNING</div>
          <h2>{t("engineTune.title")}</h2>
        </div>
        <div className="panel-head-actions">
          {tune?.installed ? (
            <span className="engine-tune-badge">{t("engineTune.installed")}</span>
          ) : null}
          <button
            className="panel-toggle"
            onClick={() => setOpen((value) => !value)}
            aria-expanded={open}
            title={t("engineTune.toggleHint")}
          >
            <Gauge size={12} />
            <span>{open ? t("engineTune.collapse") : t("engineTune.expand")}</span>
          </button>
        </div>
      </div>

      <div className="engine-tune-body">
        <p className="panel-note">{t("engineTune.intro")}</p>

        <div className="engine-tune-actions">
          <button
            className="btn btn-primary btn-sm"
            onClick={() => void apply()}
            disabled={busy !== null}
            title={t("engineTune.applyHint")}
          >
            {busy === "apply" ? <Spinner size={13} /> : <Cpu size={13} />}
            {t("engineTune.apply")}
          </button>
          <button
            className="btn btn-ghost btn-sm"
            onClick={() => void remove()}
            disabled={busy !== null || !tune?.installed}
            title={t("engineTune.removeHint")}
          >
            {busy === "remove" ? <Spinner size={13} /> : <Trash2 size={13} />}
            {t("engineTune.remove")}
          </button>
          <button className="btn btn-ghost btn-sm" onClick={() => void load()}>
            <RotateCcw size={13} /> {t("engineTune.refresh")}
          </button>
        </div>

        {tune?.warnings.map((warning) => (
          <p className="engine-tune-warning" key={warning}>{warning}</p>
        ))}
        <p className="engine-tune-note">{t("engineTune.restartNote")}</p>

        {tune?.installed ? (
          <div className="engine-tune-file">
            <code>{tune.path}</code>
            <button className="engine-tune-raw-toggle" onClick={() => setShowRaw((v) => !v)}>
              {showRaw ? t("engineTune.hideRaw") : t("engineTune.showRaw")}
            </button>
            {showRaw ? <pre>{tune.content}</pre> : null}
          </div>
        ) : null}

        <h3 className="engine-tune-subtitle">{t("engineTune.sysTitle")}</h3>
        <div className="engine-tune-checks">
          {(sys?.checks ?? []).map((check) => (
            <div className={`engine-tune-check check-${check.status}`} key={check.id}>
              <span className="engine-tune-check-icon">
                {check.status === "ok" ? (
                  <CheckCircle2 size={13} />
                ) : check.status === "warn" ? (
                  <TriangleAlert size={13} />
                ) : (
                  <Info size={13} />
                )}
              </span>
              <div className="engine-tune-check-copy">
                <strong>{check.title}</strong>
                <p>{check.detail}</p>
                {check.action && check.actionLabel ? (
                  <button
                    className="engine-tune-action"
                    onClick={() => {
                      void api
                        .openSystemPanel(check.action!)
                        .catch((error) => onError(error, t("engineTune.actionFailed")));
                    }}
                  >
                    {check.actionLabel} <ExternalLink size={10} />
                  </button>
                ) : null}
              </div>
            </div>
          ))}
          {sys && sys.checks.length === 0 ? (
            <p className="panel-note">{t("engineTune.demoHint")}</p>
          ) : null}
        </div>
      </div>
    </section>
  );
}
