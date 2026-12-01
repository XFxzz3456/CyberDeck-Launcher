import { useEffect, useState } from "react";
import { ChevronRight, Gauge, RotateCcw, Sparkles, Zap } from "lucide-react";
import { api } from "../lib/api";
import { t } from "../i18n";
import type { GamePerfPreset, GamePerfView } from "../types";
import { Spinner } from "./ui";

/** A+B：2077 性能体检（只读）+ 受控预设（备份可回滚）。 */
export function GamePerfPanel({ onError }: { onError: (error: unknown, title: string) => void }) {
  const [view, setView] = useState<GamePerfView | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<GamePerfPreset | "revert" | null>(null);
  const [open, setOpen] = useState(true);
  const [changes, setChanges] = useState<string[]>([]);

  const load = async () => {
    setLoading(true);
    try {
      setView(await api.getGamePerf());
    } catch (error) {
      onError(error, t("gamePerf.loadFailed"));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const apply = async (preset: GamePerfPreset) => {
    setBusy(preset);
    try {
      const result = await api.applyGamePerfPreset(preset);
      setView(result.view);
      setChanges(result.changed);
    } catch (error) {
      onError(error, t("gamePerf.applyFailed"));
    } finally {
      setBusy(null);
    }
  };

  const revert = async () => {
    setBusy("revert");
    try {
      setView(await api.revertGamePerf());
      setChanges([]);
    } catch (error) {
      onError(error, t("gamePerf.revertFailed"));
    } finally {
      setBusy(null);
    }
  };

  const shown = view?.options ?? [];

  return (
    <section className={`panel panel-collapsible game-perf-panel ${open ? "" : "is-collapsed"}`}>
      <div className="panel-head">
        <div>
          <div className="panel-eyebrow">// GAME PERFORMANCE</div>
          <h2>{t("gamePerf.title")}</h2>
        </div>
        <div className="panel-head-actions">
          {view?.activePreset ? (
            <span className="game-perf-badge">
              {t("gamePerf.active", {
                preset: t(
                  view.activePreset === "smooth" ? "gamePerf.smooth" : "gamePerf.quality",
                ),
              })}
            </span>
          ) : null}
          <button
            className="panel-toggle"
            onClick={() => setOpen((value) => !value)}
            aria-expanded={open}
            title={t("gamePerf.toggleHint")}
          >
            <Gauge size={12} />
            <ChevronRight size={12} />
            <span>{open ? t("gamePerf.collapse") : t("gamePerf.expand")}</span>
          </button>
        </div>
      </div>

      <div className="game-perf-body">
        <p className="panel-note">{t("gamePerf.intro")}</p>
        {loading ? <Spinner size={16} /> : null}
        {view && !view.exists && view.warnings.length > 0 ? (
          <p className="game-perf-warning">{view.warnings[0]}</p>
        ) : null}

        {view?.exists ? (
          <>
            <div className="game-perf-actions">
              <button
                className="btn btn-primary btn-sm"
                onClick={() => void apply("smooth")}
                disabled={busy !== null}
                title={t("gamePerf.smoothHint")}
              >
                {busy === "smooth" ? <Spinner size={13} /> : <Zap size={13} />}
                {t("gamePerf.smooth")}
              </button>
              <button
                className="btn btn-ghost btn-sm"
                onClick={() => void apply("quality")}
                disabled={busy !== null}
                title={t("gamePerf.qualityHint")}
              >
                {busy === "quality" ? <Spinner size={13} /> : <Sparkles size={13} />}
                {t("gamePerf.quality")}
              </button>
              <button
                className="btn btn-ghost btn-sm"
                onClick={() => void revert()}
                disabled={busy !== null || !view.backupExists}
                title={t("gamePerf.revertHint")}
              >
                {busy === "revert" ? <Spinner size={13} /> : <RotateCcw size={13} />}
                {t("gamePerf.revert")}
              </button>
              <button className="btn btn-ghost btn-sm" onClick={() => void load()} disabled={loading}>
                {t("gamePerf.refresh")}
              </button>
            </div>

            {changes.length > 0 ? (
              <div className="game-perf-changes">
                <strong>{t("gamePerf.changedTitle")}</strong>
                <ul>
                  {changes.map((line) => (
                    <li key={line}>{line}</li>
                  ))}
                </ul>
              </div>
            ) : null}

            <p className="game-perf-note">{t("gamePerf.applyNote")}</p>

            <div className="game-perf-list">
              {shown.map((option) => (
                <div className="game-perf-row" key={`${option.group}-${option.key}`}>
                  <code>{option.key}</code>
                  <span className="game-perf-value">{option.value}</span>
                  <span className="game-perf-group">{option.group}</span>
                </div>
              ))}
            </div>
          </>
        ) : null}
      </div>
    </section>
  );
}
