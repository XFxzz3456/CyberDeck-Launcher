import { motion } from "framer-motion";
import { AlertTriangle, Check, Link2, MoreHorizontal, PackageSearch } from "lucide-react";
import type { ConflictInfo, ModEntry } from "../types";
import { displayDescription, formatBytes } from "../lib/format";
import { modCardHover, modCardTap, useMotionSprings } from "../lib/motion";
import { useMotionEnabled } from "../lib/preferences";
import { CoverArt } from "./CoverArt";
import { VersionChip } from "./VersionChip";
import { Toggle } from "./ui";
import { categoryLabel, t } from "../i18n";
import { isContextMenuKey, keyboardContextMenuEvent } from "../lib/contextMenuKey";

type CardState = "deployed" | "staged" | "conflict";

const STATE_LABEL: Record<CardState, string> = {
  deployed: t("modCard.stateDeployed"),
  staged: t("modCard.stateStaged"),
  conflict: t("modCard.stateConflict"),
};

export function ModCard({
  mod,
  modConflicts,
  missingDeps = [],
  translationCount = 0,
  aiLocated = false,
  hasUpdate = false,
  updateVersion,
  versions,
  onSwitchVersion,
  onDeleteVersion,
  busy,
  onToggle,
  onOpen,
  onContextMenu,
  selectable = false,
  selected = false,
  onSelectedChange,
}: {
  mod: ModEntry;
  /** 只属于这一条模组的冲突（上层按 id 分好组；卡片自己不再全表扫描）。 */
  modConflicts: ConflictInfo[];
  missingDeps?: string[];
  /** 已绑定的汉化子包数量：>0 时封面上打「中」徽标。 */
  translationCount?: number;
  /** 已生成 AI 汉化覆盖层：徽标显示「中·AI」，区别于人工汉化包。 */
  aiLocated?: boolean;
  /** #1 更新检查命中：封面上打 UPD 徽标。 */
  hasUpdate?: boolean;
  updateVersion?: string;
  /** 同一个 mod 的全部版本（新→旧）。长度 > 1 时封面底栏换成版本切换胶囊。 */
  versions?: ModEntry[];
  onSwitchVersion?: (mod: ModEntry) => void;
  /** 删除某个版本（Vortex 托管条目不给）。 */
  onDeleteVersion?: (mod: ModEntry) => void;
  busy: boolean;
  onToggle: (enabled: boolean) => void;
  onOpen: () => void;
  onContextMenu?: (event: React.MouseEvent) => void;
  /** 批量选择（看板【mod 列表及切换功能】）：多选模式下封面左上角出复选框。 */
  selectable?: boolean;
  selected?: boolean;
  onSelectedChange?: (checked: boolean) => void;
}) {
  const hasConflict = modConflicts.length > 0;
  const state: CardState = hasConflict ? "conflict" : mod.enabled ? "deployed" : "staged";
  const stateLabel = STATE_LABEL[state];
  const missingTitle =
    missingDeps.length > 0
      ? t("modCard.missingTitle", { deps: missingDeps.join("、") })
      : undefined;

  // 双语标题：有中文译名时标题用译名、原名降级为副行；没有译名就保持原名单行。
  const translatedName = (mod.translatedName ?? "").trim();
  const hasTranslatedName = translatedName.length > 0;
  const displayName = hasTranslatedName ? translatedName : mod.name;

  // 动效开：抬升/收缩交给 framer（transform 由它独占）；关：CSS :hover 接管。
  const motionEnabled = useMotionEnabled();
  const springs = useMotionSprings();

  return (
    <motion.article
      className={`mod-card state-${state} ${mod.enabled ? "is-enabled" : "is-disabled"} ${busy ? "is-busy" : ""}`}
      data-state={state}
      whileHover={motionEnabled ? modCardHover : undefined}
      whileTap={motionEnabled ? modCardTap : undefined}
      transition={springs.hover}
      onClick={(event) => {
        // 多选模式下点卡片 = 切换选中（打开详情交给双击/回车），避免误触。
        if (selectable && onSelectedChange) {
          event.preventDefault();
          onSelectedChange(!selected);
          return;
        }
        onOpen();
      }}
      onContextMenu={onContextMenu}
      data-selected={selectable && selected ? "true" : undefined}
      onKeyDown={(event) => {
        // 菜单键 / Shift+F10：与鼠标右键等价，菜单里的键盘导航负责后续操作。
        if (onContextMenu && isContextMenuKey(event)) {
          event.preventDefault();
          event.stopPropagation();
          onContextMenu(keyboardContextMenuEvent(event.currentTarget));
          return;
        }
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onOpen();
        }
      }}
      tabIndex={0}
      role="button"
      aria-label={t("modCard.cardAria", { name: mod.name, state: stateLabel })}
    >
      <div className="mod-cover">
        {selectable ? (
          <label
            className="card-check"
            onClick={(event) => event.stopPropagation()}
            title={t("modCard.selectAria")}
          >
            <input
              type="checkbox"
              checked={selected}
              onChange={(event) => onSelectedChange?.(event.target.checked)}
              aria-label={t("modCard.selectAria")}
            />
            <Check size={12} strokeWidth={3} />
          </label>
        ) : null}
        {!mod.coverPath && !mod.coverCachePath && mod.nexusCoverUrl ? (
          // 三级回落：包内封面 → 本地缓存 → 远程地址。
          // 远程只在两者都没有时才用：它每渲染一次就发一次请求，CDN 慢或被墙
          // 就是一片空白（Vortex 能显示，是因为它先把图下载到本地）。
          <img
            className="mod-cover-photo"
            src={mod.nexusCoverUrl}
            alt={mod.name}
            loading="lazy"
            referrerPolicy="no-referrer"
            onError={(event) => {
              event.currentTarget.style.display = "none";
            }}
          />
        ) : null}
        <CoverArt
          id={mod.id}
          name={mod.name}
          category={mod.category}
          coverPath={mod.coverPath ?? mod.coverCachePath}
        />
        <div className="cover-topline">
          <span className={`card-state-badge state-${state}`}>
            <i />
            {stateLabel}
          </span>
          <div className="cover-badges">
            {mod.origin === "modpack" ? (
              <span className="cover-source cover-pack" title={t("modCard.packTitle")}>
                {t("modCard.packBadge")}
              </span>
            ) : null}
            {mod.nexus ? <span className="cover-source">{t("modCard.nexusBadge")}</span> : null}
            {hasUpdate ? (
              <span
                className="cover-upd"
                title={
                  updateVersion
                    ? t("modCard.updateTitleVersion", { version: updateVersion })
                    : t("modCard.updateTitle")
                }
              >
                {t("modCard.updBadge")}
              </span>
            ) : null}
            {aiLocated ? (
              <span
                className="cover-lang cover-lang-ai"
                title={t("modCard.aiLocTitle")}
              >
                {t("modCard.aiLocBadge")}
              </span>
            ) : translationCount > 0 ? (
              <span
                className="cover-lang"
                title={t("modCard.translationTitle", { count: translationCount })}
              >
                {t("modCard.translationBadge")}
                {translationCount > 1 ? translationCount : ""}
              </span>
            ) : null}
            {missingDeps.length > 0 ? (
              <span className="cover-missing" title={missingTitle}>
                <PackageSearch size={11} /> {t("modCard.missingBadge")}
              </span>
            ) : null}
            {hasConflict ? (
              <span
                className="cover-conflict"
                title={t("modCard.conflictCount", { count: modConflicts.length })}
              >
                <AlertTriangle size={11} /> {modConflicts.length}
              </span>
            ) : null}
          </div>
        </div>
        <div className="cover-bottomline">
          {versions && versions.length > 1 ? (
            <VersionChip
              current={mod}
              versions={versions}
              busy={busy}
              onSwitch={(next) => onSwitchVersion?.(next)}
              onDelete={onDeleteVersion ? (next) => onDeleteVersion(next) : undefined}
            />
          ) : (
            <span className="cover-version">v{mod.version ?? "—"}</span>
          )}
          <span className="cover-category">{categoryLabel(mod.category)}</span>
        </div>
        {busy ? (
          <div className="card-busy">
            <span className="loader-bar" />
            <span>{mod.enabled ? t("modCard.busyUndeploy") : t("modCard.busyDeploy")}</span>
          </div>
        ) : null}
      </div>

      <div className="mod-body">
        <div className="mod-title-row">
          {/* 收编（接管）标记：物理文件还在外部工具（Vortex）/游戏目录里，
              用户在禁用/卸载前应该心里有数（2026-11-01 通知重构任务·三）。 */}
          {(mod.origin === "adopted") && (
            <span className="adopted-tag" title={t("modCard.adoptedTagTitle")}>
              {t("modCard.adoptedTag")}
            </span>
          )}
          {/* Vortex 托管：关闭只改启动器标记，物理文件仍由 Vortex 部署在游戏目录。
              显式提示，避免用户误以为关了就等于文件撤离（版本回退时会因此闪退）。 */}
          {mod.origin === "vortex" && (
            <span
              className="adopted-tag vortex-tag"
              title={t("modCard.vortexTagTitle")}
              onClick={(event) => {
                event.stopPropagation();
                onOpen();
              }}
            >
              {t("modCard.vortexTag")}
            </span>
          )}
          <h3 title={hasTranslatedName ? `${displayName} · ${mod.name}` : mod.name}>{displayName}</h3>
        </div>
        {/* 原名副行：单行省略 + 紧凑行高，卡片是固定高度（`.mod-card` 310px、overflow: hidden），
            多出来的这一行不许把 .mod-meta 挤到 hover 才出现的 .mod-footer 底下。 */}
        {hasTranslatedName ? (
          <div className="mod-name-original" title={mod.name}>
            {mod.name}
          </div>
        ) : null}
        <div className="mod-byline">
          <span>{mod.author || t("modCard.unknownAuthor")}</span>
          <span className="meta-dot" />
          <span>{mod.version ? `v${mod.version}` : t("modCard.noVersion")}</span>
        </div>
        {/* 双语卡片多了一行标题，描述收到一行以保住固定高度的余量（调用方补好样式后可回退）。 */}
        <p className="mod-desc" style={hasTranslatedName ? { WebkitLineClamp: 1 } : undefined}>
          {displayDescription(mod.description) || t("modCard.noDescription")}
        </p>
        <div className="mod-meta">
          <span>{mod.fileCount} {t("modCard.filesLabel")}</span>
          <span className="meta-dot" />
          <span>{formatBytes(mod.sizeBytes)}</span>
          {mod.deployedFiles.length > 0 ? (
            <>
              <span className="meta-dot" />
              <span className="meta-link">
                <Link2 size={10} /> {mod.deployedFiles.length}
              </span>
            </>
          ) : null}
        </div>
        {missingDeps.length > 0 ? (
          <div className="card-missing-line" title={missingTitle}>
            <PackageSearch size={11} /> {t("modCard.missingInline", { deps: missingDeps.join(" / ") })}
          </div>
        ) : null}
      </div>

      <div className="mod-footer">
        <span className={`status-label state-${state}`}>{stateLabel}</span>
        <div className="card-actions">
          <span className="card-toggle-copy">
            {mod.enabled ? t("modCard.enabled") : t("modCard.staged")}
          </span>
          <Toggle
            checked={mod.enabled}
            onChange={onToggle}
            disabled={busy}
            label={t("modCard.toggleAria", {
              action: mod.enabled ? t("modCard.disable") : t("modCard.enable"),
              name: mod.name,
            })}
          />
          <span className="card-action-sep" />
          <button
            className="card-action-btn"
            onClick={(event) => {
              event.stopPropagation();
              onOpen();
            }}
            aria-label={t("modCard.detail")}
            title={t("modCard.viewDetail")}
          >
            <MoreHorizontal size={14} />
          </button>
        </div>
      </div>
    </motion.article>
  );
}
