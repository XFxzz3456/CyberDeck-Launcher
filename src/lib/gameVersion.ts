/**
 * 游戏版本 → 社区通行叫法。
 *
 * 后端 `game::file_version` 优先读 exe 的**产品版本**（CDPR 自己写的市场号，
 * 例如 2.3.1），所以正常情况下这里拿到的就是 `2.3`，只需原样透传。下面的
 * 内部号锚点表是兜底：只有当版本资源里产品版本为空、后端退回四段内部号
 * （`3.0.80.51928`）时才会用到。
 *
 * 锚点只登记实测过的对应关系，**精确匹配第三段**，不做区间猜测——猜错一个桶
 * 会让 2.3.1 的玩家看到「2.5」，比显示"未知"更误导。新增锚点时阈值口径必须与
 * Rust 端 `src-tauri/src/gamever.rs` 的 `INTERNAL_ANCHORS` 逐项一致。
 */
import { t } from "../i18n";

export interface GameVersionLabel {
  /** 界面上显示的社区叫法，例如 `2.3` / `旧版 (2.0 及以下)`。 */
  label: string;
  /** 是否命中映射表（false = 认不出来，label 是兜底值）。 */
  mapped: boolean;
  /** 悬停提示里展示的原始版本串。 */
  raw: string;
  /** 是否是 CDPR 内部四段号（true 表示 label 来自锚点表而非原样透传）。 */
  internal: boolean;
}

/** 完全认不出来时的标签（文案在词表 gameVersion.unknown）。 */
export const unknownVersionLabel = (): string => t("gameVersion.unknown");
/** 编号还停留在 2.0 之前老结构时的标签（文案在词表 gameVersion.legacy）。 */
export const legacyVersionLabel = (): string => t("gameVersion.legacy");

/** 内部号第三段 → 社区版本的实测锚点（与 Rust 端 INTERNAL_ANCHORS 一致）。 */
const INTERNAL_ANCHORS: Array<{ patch: number; label: string }> = [
  // 3.0.80.51928 → 产品版本 2.3.1.0（2026-12-01 本机实测）
  { patch: 80, label: "2.3" },
];

/** `3.0.80.51928` → `[3, 0, 80, 51928]`；非数字段一律当 0。 */
function segments(raw: string): number[] {
  return raw
    .trim()
    .replace(/^[vV]/, "")
    .split(/[.\-_\s()]+/)
    .filter(Boolean)
    .map((part) => {
      const digits = /^\d+/.exec(part);
      return digits ? Number.parseInt(digits[0], 10) : 0;
    });
}

/** 解析成社区版本标签；空串返回 null，调用方回退显示「未知」。 */
export function gameVersionLabel(raw: string | null | undefined): GameVersionLabel | null {
  const value = (raw ?? "").trim();
  if (!value) return null;
  const parts = segments(value);
  if (parts.length === 0) return null;

  // 1) CDPR 内部号：3.0.x.y —— 只认实测锚点。
  if (parts[0] === 3 && (parts[1] ?? 0) === 0) {
    const patch = parts[2] ?? 0;
    const hit = INTERNAL_ANCHORS.find((entry) => entry.patch === patch);
    if (hit) {
      return { label: hit.label, mapped: true, raw: value, internal: true };
    }
    if (patch < 30) {
      return { label: legacyVersionLabel(), mapped: true, raw: value, internal: true };
    }
    // 锚点之间的内部号：不认识就说不认识，绝不贴一个猜的版本号。
    return { label: unknownVersionLabel(), mapped: false, raw: value, internal: true };
  }

  // 2) 市场号（2.3 / 2.21）原样透传前两段。
  if (parts[0] === 2) {
    return {
      label: parts.length > 1 ? `${parts[0]}.${parts[1]}` : String(parts[0]),
      mapped: true,
      raw: value,
      internal: false,
    };
  }

  // 3) 认不出来（未来的 4.x 内部号等）：明确说未知，不猜。
  return { label: unknownVersionLabel(), mapped: false, raw: value, internal: false };
}

/** 一行文案里的版本部分：`2.5`。 */
export function gameVersionText(raw: string | null | undefined): string | null {
  return gameVersionLabel(raw)?.label ?? null;
}

/** 带「版本」后缀的完整说法：`2.5 版本` / `未知版本`。 */
export function gameVersionWithSuffix(raw: string | null | undefined): string | null {
  const parsed = gameVersionLabel(raw);
  if (!parsed) return unknownVersionLabel();
  // 「旧版 (2.0 及以下)」「未知版本」本身就是完整说法，不再叠后缀。
  return parsed.internal && parsed.mapped
    ? t("gameVersion.suffix", { version: parsed.label })
    : parsed.label;
}

/**
 * 社区版本号是否达到某个门槛。
 *
 * 必须按数值比较：`2.21` 是 2.2 的第 21 个补丁，比 `2.5` 旧；如果按
 * 「主.次」两段解析成 (2, 21) vs (2, 5)，会得出 2.21 更新的错误结论。
 * 读不到版本号（或已判为未知）时返回 null——调用方据此走中性文案，而不是猜。
 */
export function versionAtLeast(
  raw: string | null | undefined,
  floor: string,
): boolean | null {
  const current = gameVersionLabel(raw);
  if (!current || !current.mapped) return null;
  const currentValue = Number.parseFloat(current.label);
  const floorValue = Number.parseFloat(floor);
  if (!Number.isFinite(currentValue) || !Number.isFinite(floorValue)) return null;
  return currentValue >= floorValue;
}
