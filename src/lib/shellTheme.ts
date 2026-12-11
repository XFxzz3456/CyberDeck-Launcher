/**
 * 内置浏览器外壳的皮肤桥接。
 *
 * 外壳是独立 WebView2 用户数据目录，和主窗口不共享 localStorage，读不到
 * 主题配置；因此由主窗口把**计算后的 CSS 变量**推给主进程，外壳启动时再拉取。
 * 用计算值而非复制 tokens.css：自定义强调色、明暗、字体覆盖都能原样带过去，
 * 也不会出现两份样式表长期漂移。
 */
import { invoke } from "@tauri-apps/api/core";

/** 与后端 publish_theme 白名单一致；只推外壳真正用得到的变量。 */
const VARS = [
  "--bg", "--bg-rgb", "--bg-2", "--panel", "--panel-2", "--panel-3",
  "--line", "--line-soft", "--line-hot", "--text", "--text-2", "--muted", "--muted-2",
  "--accent", "--accent-rgb", "--accent-soft", "--accent-hover", "--accent-ink",
  "--accent-ink-rgb", "--accent-text", "--accent-text-rgb", "--accent-text-hover",
  "--cyan", "--red", "--green", "--orange", "--ok", "--warn", "--danger",
  "--font", "--display", "--mono", "--shadow", "--ui-scale",
  "--btn-cut", "--cut-panel", "--cut-card", "--cut-tile",
  "--nav-mark-width", "--nav-mark-glow", "--panel-rule-width", "--panel-rule-opacity",
  "--scanline-opacity", "--grid-opacity", "--corner-opacity",
] as const;

interface ThemeSnapshot {
  vars: Record<string, string>;
  style: string;
  mode: string;
}

let timer: number | undefined;
let disposed = false;

function snapshot(): ThemeSnapshot {
  const computed = getComputedStyle(document.documentElement);
  const vars: Record<string, string> = {};
  for (const key of VARS) {
    const value = computed.getPropertyValue(key).trim();
    if (value) vars[key] = value;
  }
  return {
    vars,
    style: document.documentElement.dataset.style || "ncpd",
    mode: document.documentElement.dataset.mode || "dark",
  };
}

function push() {
  if (disposed || !("__TAURI_INTERNALS__" in window)) return;
  window.clearTimeout(timer);
  timer = window.setTimeout(() => {
    void invoke("nexus_browser_publish_theme", { theme: snapshot() }).catch(() => {
      // 外壳没开时后端仍然接受快照（下次打开直接用），失败也不影响主窗口。
    });
  }, 150);
}

/**
 * 挂载一次即可：主题属性或内联变量（自定义强调色/字体/缩放）变化时自动同步。
 * 首次立即推一次，避免打开浏览器时外壳读到空快照。
 */
export function installShellThemeBridge(): void {
  if (disposed || !("__TAURI_INTERNALS__" in window)) return;
  push();
  new MutationObserver(push).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-style", "data-theme", "data-mode", "style"],
  });
}
