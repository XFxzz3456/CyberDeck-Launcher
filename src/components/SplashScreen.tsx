import { useEffect, useRef, useState } from "react";
import { ArasakaBoot } from "./ArasakaBoot";
import { LogoMark } from "./LogoMark";
import "./SplashScreen.css";

/** 荒坂主题的引导时长（100% 速度下的基准值）。 */
const ARASAKA_HOLD_MS = 1420;
const ARASAKA_FADE_MS = 320;
/** 其余主题沿用原来的 620 + 200。 */
const PLAIN_HOLD_MS = 620;
const PLAIN_FADE_MS = 200;

const ARASAKA_THEME = "arasaka2077";

/**
 * 首帧 splash（看板【9】）。
 *
 * 三条硬约束：
 * 1. 短——Tauri/WebView2 冷启动本来就有延迟，动画再长就变成"启动更慢"。
 *    通用主题 820ms；荒坂主题要演完一段终端引导，约 1.7s，代价是用户可点击跳过。
 * 2. 任意点击/按键立即跳过，不等计时器。
 * 3. 只做视觉层，不参与初始化：到点就卸载，绝不阻塞真实加载。
 */
export function SplashScreen({
  enabled,
  onDone,
}: {
  enabled: boolean;
  onDone: () => void;
}) {
  const [leaving, setLeaving] = useState(false);
  const finished = useRef(false);
  // 主题/动效在挂载前就已经写到 <html> 上（theme.ts / applyPreferences 先于渲染），
  // 这里同步读一次即可，不用订阅——splash 只活一秒多，中途换主题的场景不存在。
  const [boot] = useState(() => readBootPlan());

  useEffect(() => {
    if (!enabled) {
      onDone();
      return;
    }
    const { hold, fade } = boot;
    const skip = () => {
      if (finished.current) return;
      finished.current = true;
      setLeaving(true);
      // 淡出/擦除结束后再卸载，与 CSS 里的离场时长保持一致。
      window.setTimeout(onDone, fade);
    };
    const timer = window.setTimeout(skip, hold);
    window.addEventListener("pointerdown", skip, { once: true });
    window.addEventListener("keydown", skip, { once: true });
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pointerdown", skip);
      window.removeEventListener("keydown", skip);
    };
  }, [enabled, onDone, boot]);

  if (!enabled) return null;

  if (boot.arasaka) {
    return (
      <div className={`splash splash--arasaka${leaving ? " is-leaving" : ""}`} role="presentation">
        <ArasakaBoot />
      </div>
    );
  }

  return (
    <div className={`splash${leaving ? " is-leaving" : ""}`} role="presentation">
      <div className="splash-mark">
        {/* 2026-11-03：字面「CD」换成图形徽章。这里底板是实心 accent 色块，
            所以图形走 .splash-mark 的 color（= --accent-ink）反色显示。 */}
        <LogoMark size={44} />
        <span className="splash-scan" />
      </div>
      <div className="splash-text">LOADING // CYBERDECK</div>
    </div>
  );
}

/**
 * 决定这一帧走哪套动画，以及要挂多久。
 *
 * - 只有荒坂主题 + 动效开着 + 系统没要求减少动态效果，才演终端引导；
 *   「界面动效」关掉时（`--motion-scale` 为 0）立即退化成静态一帧，不硬拖 1.7 秒。
 * - 所有时长乘 `--motion-scale`，与全站动效速度滑块同一口径。
 */
function readBootPlan(): { arasaka: boolean; hold: number; fade: number } {
  if (typeof document === "undefined") {
    return { arasaka: false, hold: PLAIN_HOLD_MS, fade: PLAIN_FADE_MS };
  }
  const root = document.documentElement;
  const arasakaTheme = root.getAttribute("data-theme") === ARASAKA_THEME;
  const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  const raw = Number.parseFloat(
    getComputedStyle(root).getPropertyValue("--motion-scale") || "1",
  );
  const scale = Number.isFinite(raw) ? Math.max(0, raw) : 1;

  if (!arasakaTheme) {
    return { arasaka: false, hold: PLAIN_HOLD_MS, fade: PLAIN_FADE_MS };
  }
  if (reduce || scale === 0) {
    // 静态一帧：只留"机器已就绪"的画面，400ms 后淡出。
    return { arasaka: true, hold: 400, fade: 200 };
  }
  return {
    arasaka: true,
    hold: Math.round(ARASAKA_HOLD_MS * scale),
    fade: Math.round(ARASAKA_FADE_MS * scale),
  };
}
