//! 游戏内部版本号 → 社区版本叫法。
//!
//! 为什么需要这一层：`Cyberpunk2077.exe` 的文件版本是 CDPR 的内部四段号
//! （实测 2.3.1 为 `3.0.80.51928`），而玩家、Mod 作者、Nexus 页面上说的都是
//! 「2.3」「2.5」这类市场版本号。界面直接显示四段号等于给用户一串看不懂的
//! 数字，排查兼容性问题时也没法跟作者对话。
//!
//! **首选来源是 exe 的产品版本**（`game::file_version` 已改成优先读它），那
//! 里面就是 CDPR 自己写的市场号，不需要猜。本模块的锚点表只是兜底：产品版本
//! 缺失（0.0.0.0）时才会用到，因此只登记**实测过**的对应关系——猜错一个桶会
//! 让 2.3.1 的玩家看到「2.5」，比显示"未知"更误导。
//!
//! 维护方式：拿到新版本时先看 exe 的产品版本；只有产品版本为空、必须靠内部号
//! 判断时，才按实测往 [`INTERNAL_ANCHORS`] 补一行（精确匹配第三段）。

use serde::{Deserialize, Serialize};

/// 内部号第三段 → 社区版本的**实测锚点**，精确匹配，不做区间猜测。
const INTERNAL_ANCHORS: &[(u32, &str)] = &[
    // 3.0.80.51928 → 产品版本 2.3.1.0（2026-12-01 本机实测，Steam 回到 2.3 版）
    (80, "2.3"),
];

/// 低于所有锚点、且编号还停留在旧结构（第三段 < 30）时的兜底标签。
pub const LEGACY_LABEL: &str = "旧版 (2.0 及以下)";
/// 完全认不出来时的标签。
pub const UNKNOWN_LABEL: &str = "未知版本";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameVersionInfo {
    /// 原始版本串：正常是产品版本（`2.3`），产品版本缺失时才是内部四段号
    /// （`3.0.80.51928`）。界面上放进 title 供排查时对照。
    pub raw: String,
    /// 社区叫法（`2.3` / `旧版 (2.0 及以下)` / `未知版本`）。
    pub label: String,
    /// 是否命中已知映射。false = label 是兜底值，界面应避免据此下结论。
    pub matched: bool,
    /// 是否是 CDPR 内部四段号（true 表示 label 来自锚点表而不是原样透传）。
    pub internal: bool,
}

/// 把版本串拆成数字段：`3.0.88.46235` → `[3, 0, 88, 46235]`。
fn segments(raw: &str) -> Vec<u32> {
    raw.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '_', ' ', '(', ')'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().unwrap_or(0)
        })
        .collect()
}

/// 主入口：任意版本串 → [`GameVersionInfo`]。
pub fn describe(raw: &str) -> GameVersionInfo {
    let value = raw.trim().to_string();
    let parts = segments(&value);

    // 空串 / 解析不出任何数字：明确说"未知"，不猜。
    if parts.is_empty() || value.is_empty() {
        return GameVersionInfo {
            raw: value,
            label: UNKNOWN_LABEL.to_string(),
            matched: false,
            internal: false,
        };
    }

    // 1) CDPR 内部号：3.0.x.y —— 只认实测锚点，不按区间猜。
    if parts[0] == 3 && parts.get(1).copied().unwrap_or(0) == 0 {
        let patch = parts.get(2).copied().unwrap_or(0);
        if let Some((_, label)) = INTERNAL_ANCHORS.iter().find(|(floor, _)| *floor == patch) {
            return GameVersionInfo {
                raw: value,
                label: (*label).to_string(),
                matched: true,
                internal: true,
            };
        }
        // 编号结构还是 2.0 之前的老样子（第三段个位数/十几）：给"旧版"结论。
        if patch < 30 {
            return GameVersionInfo {
                raw: value,
                label: LEGACY_LABEL.to_string(),
                matched: true,
                internal: true,
            };
        }
        // 落在锚点之间的内部号：不认识就说不认识，绝不贴一个猜的版本号。
        return GameVersionInfo {
            raw: value,
            label: UNKNOWN_LABEL.to_string(),
            matched: false,
            internal: true,
        };
    }

    // 2) 少数安装包/存档直接写市场号（2.21 / 2.5）：原样透传前两段。
    if parts[0] == 2 {
        let label = match parts.get(1) {
            Some(minor) => format!("{}.{minor}", parts[0]),
            None => parts[0].to_string(),
        };
        return GameVersionInfo {
            raw: value,
            label,
            matched: true,
            internal: false,
        };
    }

    // 3) 其它（未来的 4.x 内部号、乱码）：不猜，交给界面显示"未知版本"。
    GameVersionInfo {
        raw: value,
        label: UNKNOWN_LABEL.to_string(),
        matched: false,
        internal: false,
    }
}

/// 两次版本号是否属于同一个市场版本（`3.0.80.51928` 与 `2.3` 视为同一个）。
///
/// 用途是"游戏更新熔断"：升级启动器读取方式时（内部号 → 产品版本），同一个
/// 游戏会被读成两种写法，如果按字符串比较就会误报「游戏已更新，请确认前置」。
pub fn same_release(previous: &str, current: &str) -> bool {
    if previous.trim() == current.trim() {
        return true;
    }
    let a = describe(previous);
    let b = describe(current);
    if a.matched && b.matched {
        let key = |label: &str| -> String { label.chars().filter(char::is_ascii_digit).collect() };
        return key(&a.label) == key(&b.label);
    }
    // 一边是老数据里的内部四段号、另一边是产品版本市场号：两套编号换算不了，
    // 按"同一个版本"处理——宁可漏一次提醒，也不要每个老用户升级启动器都被
    // 误报「游戏已更新」。下一次启动存的就是市场号，之后恢复正常比较。
    a.internal != b.internal
}

/// 只要标签的便捷封装（当前仅测试与断言脚本使用）。
#[cfg(test)]
pub fn label(raw: &str) -> String {
    describe(raw).label
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 实测值：本机 2.3.1 的 exe 文件版本是 3.0.80.51928，产品版本写的是 2.3.1。
    #[test]
    fn measured_231_build_maps_to_23() {
        let info = describe("3.0.80.51928");
        assert_eq!(info.label, "2.3");
        assert!(info.matched && info.internal);
        assert_eq!(info.raw, "3.0.80.51928", "原始号要留住，界面放进 title");
    }

    /// 锚点之间 / 锚点之外的内部号：明确"未知"，不再按区间猜版本。
    /// 这条是 2.3.1 被显示成 2.5 的回归测试——猜错比不认识的代价大得多。
    #[test]
    fn unanchored_internal_builds_are_unknown_not_guessed() {
        for raw in ["3.0.88.46235", "3.0.79.1", "3.0.65.1"] {
            let info = describe(raw);
            assert_eq!(info.label, UNKNOWN_LABEL, "{raw} 不该被硬塞进某个桶");
            assert!(!info.matched, "{raw} 不该被标成已识别");
        }
    }

    /// 编号还是 2.0 之前的老结构：给"旧版"结论，而不是留着内部号或说未知。
    #[test]
    fn ancient_internal_build_is_legacy_not_30() {
        let info = describe("3.0.12.1");
        assert_eq!(info.label, LEGACY_LABEL);
        assert!(info.matched);
        assert_ne!(info.label, "3.0", "绝不能退化成前三段截取");
    }

    /// 读法升级后，同一个游戏会同时存在内部号与产品版本两种写法：
    /// 熔断判定必须认成同一个版本，否则老用户一升级就误报「游戏已更新」。
    #[test]
    fn same_release_accepts_internal_and_product_spellings() {
        assert!(same_release("3.0.80.51928", "2.3"));
        assert!(same_release("2.3", "3.0.80.51928"));
        assert!(same_release("2.3", "2.3"));
        assert!(!same_release("2.3", "2.5"), "真的升版本必须锁住");
        // 老数据里的内部号（3.0.88）不在锚点上、换不出市场号：按同一版本处理，
        // 否则每个老用户升级启动器都会看到一次假的「游戏已更新」。
        assert!(same_release("2.3", "3.0.88.46235"));
    }

    /// 市场号原样透传：`2.21` 必须还是 `2.21`，不能被当成内部号重算。
    #[test]
    fn market_numbers_pass_through() {
        assert_eq!(label("2.21"), "2.21");
        assert_eq!(label("2.5"), "2.5");
        assert_eq!(label("v2.5.0"), "2.5");
    }

    /// 认不出来时明确 unknown，且 matched=false，界面不会拿它下结论。
    #[test]
    fn unrecognized_versions_are_flagged_not_guessed() {
        for raw in ["", "   ", "abc", "4.1.2.3"] {
            let info = describe(raw);
            assert_eq!(info.label, UNKNOWN_LABEL, "{raw:?} 应显示未知版本");
            assert!(!info.matched, "{raw:?} 不该被标成已识别");
        }
    }
}
