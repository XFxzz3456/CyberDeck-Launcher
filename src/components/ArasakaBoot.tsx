import type { CSSProperties } from "react";

/**
 * 荒坂主题专属首帧：一次"接入荒坂内网"的终端引导（看板【9】）。
 *
 * 为什么单独做：其余主题的 splash 是 620ms 的徽章扫光，克制但通用；荒坂 2077
 * 这套 UI 抄的是游戏里的终端，开场就该像在破解一台机器——握手、验 ICE、挂
 * 归档卷、载入模块，最后 ACCESS GRANTED。
 *
 * 三条红线与通用 splash 一致：
 * 1. 纯视觉层，不参与初始化；到点卸载，绝不阻塞真实加载。
 * 2. 点击/按键立即跳过（由 SplashScreen 统一接管）。
 * 3. 尊重「界面动效」开关与系统「减少动态效果」：关闭时只留一帧静态画面。
 *
 * 所有时长/延迟都乘 `--motion-scale`，跟全站动效速度滑块同一条缩放口径，
 * 所以用户把速度调到 60% 时这套引导也会同步变快，不会自顾自慢半拍。
 */
const BOOT_LINES: { key: string; value: string; state: string }[] = [
  { key: "HANDSHAKE", value: "MIKOSHI RELAY / 443", state: "OK" },
  { key: "ICE SCAN", value: "BLACKWALL EDGE", state: "CLEAR" },
  { key: "DECRYPT", value: "/ARCHIVE/PC/MOD", state: "232 VOL" },
  { key: "LOAD ORDER", value: "MODLIST SYNC", state: "198" },
  { key: "IDENTITY", value: "OPERATOR // LOCAL", state: "GRANTED" },
];

export function ArasakaBoot() {
  return (
    <>
      <div className="boot-shell" role="presentation">
        {/* CRT 底噪：扫描线 + 暗角，静止不动，避免 1.5 秒里画面在抖。 */}
        <div className="boot-crt" aria-hidden="true" />
        {/* 一道横扫的高光，给"通电"的瞬时感。 */}
        <div className="boot-sweep" aria-hidden="true" />

        <header className="boot-head">
          <img className="boot-brand" src="/theme-assets/arasaka-wordmark.svg" alt="" />
          <span className="boot-head-tag">NETRUNNER // SECURE LINK</span>
        </header>

        <div className="boot-log">
          {BOOT_LINES.map((line, index) => (
            <div
              className="boot-line"
              key={line.key}
              style={{ "--i": index } as CSSProperties}
            >
              <span className="boot-key">{line.key}</span>
              <span className="boot-dots" aria-hidden="true" />
              <span className="boot-val">{line.value}</span>
              <span className="boot-state">{line.state}</span>
            </div>
          ))}
        </div>

        <div className="boot-meter" aria-hidden="true">
          <i />
        </div>

        <div className="boot-grant">
          <span className="boot-grant-text">ACCESS GRANTED</span>
          <span className="boot-grant-sub">WELCOME BACK, OPERATOR</span>
        </div>
      </div>

      {/* 终端状态栏：压在屏幕底部，给中间那块留白一点交代，也补齐"机器在跑"的观感。
          必须放 shell 外面——shell 上的 filter 动画会成为 fixed 定位的包含块，
          放里面就会被拽到 ACCESS GRANTED 那一行上重叠。 */}
      <footer className="boot-foot">
        <span>ARASAKA INTRANET // 4.2.1</span>
        <span>SECURE BOOT · LOCAL ONLY</span>
      </footer>
    </>
  );
}
