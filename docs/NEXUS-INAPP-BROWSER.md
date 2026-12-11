# 内置 Nexus 浏览窗口（open_nexus_browser）

> 2026-11-10 落地。目的：不用切系统浏览器，在启动器内浏览 Nexus 并直接接管下载。

## 行为

| 项 | 实现 |
|---|---|
| 窗口 | `nexus-browser`，1280×860，可缩放，**无系统装饰**；外壳自绘标题栏（`data-tauri-drag-region="deep"` 拖动 + 双击最大化），重复点击复用并开新标签 |
| 外壳 | `nexus-shell` WebView（顶部 52px 单行工具栏）加载 `nexus-shell-v9.html`：导航、标签、地址栏、Edge 图标、更多操作与窗口控制；样式全部走启动器主题变量，与主窗口同皮肤 |
| 缩放 | 更多操作内的 −/百分比/+ 控件，点百分比回 100%；Ctrl+滚轮同样缩放；范围 0.5x–2.0x，新标签继承当前值 |
| 系统浏览器 | 右侧 Edge 图标按钮调 `open_url`，用当前地址在默认浏览器打开 |
| 网页 | `nexus-tab-N` WebView（外壳下方）渲染 Nexus；网页标签共用持久化 `data_directory`；**零 IPC 权限**（capability 按 webview 只授 `nexus-shell`） |
| 标签标题 | `on_document_title_changed` 回调把真实标题推给外壳；地址随导航更新 |
| 皮肤同步 | 主窗口 `shellTheme.ts` 监听主题属性变化，把计算后的 CSS 变量推给主进程；外壳启动/收到事件时拉取快照套用。45 个变量白名单防 CSS 注入 |
| 落地页 | `https://www.nexusmods.com/cyberpunk2077` |
| Cloudflare | 网页 WebView 用标准 Edge UA（默认 WebView2 UA 会被 Cloudflare 判为机器人，验证页永远失败）；白名单放行 `challenges.cloudflare.com` 等验证域名 |
| 外壳打包 | Vite 单独构建外壳入口，脚本通过同源静态文件加载，符合生产 CSP |
| 登录态 | 所有网页标签复用原首个标签的 `cyberdeck-data/EBWebView-Nexus-v2/nexus-tab-1`，关闭窗口后保留 Cookie |
| 站内导航 | 仅 `nexusmods.com` 与 `*.nexusmods.com` 放行；`about:` / `data:` / `blob:` 放行（WebView 内部页） |
| 外部链接 | 交给系统浏览器（`explorer` 转交，与 `open_url` 同一条成熟路径），窗口留在 Nexus |
| `nxm://` | 在导航处理器里拦截，转交 `lib.rs::intake_nxm`，**与协议拉起/单实例转交走同一收件箱与 `nxm-link` 事件**，解析与下载核心零改动 |

## 为什么这样接

- `on_navigation` 返回 `false` 即可阻止 WebView 自己处理 `nxm:`，同时我们手动投递，避免「WebView 弹系统协议框」或「依赖注册表/单实例」的时序问题。
- 即使用户没接管 `nxm://` 协议，内置窗口里的下载按钮也能工作——这条路径不依赖注册表。
- 收件箱本身按 `uri` 去重，所以「导航拦截 + 系统协议转发」同时命中也不会下两遍。

## 已知边界（2026-12-11 收尾版，未真机验收）

1. **多 WebView 仍是 unstable API**：`Window::add_child` 已编译通过、真机可创建窗口并加载 Nexus（2026-12-11 验证），但 API 仍标 unstable，Tauri 升级需回归。
2. **标签切换**：原生端记录实际活动标签。关闭活动标签会切换到相邻标签，关闭最后一页会关闭窗口。
3. **窗口缩放**：原生窗口的尺寸和 DPI 事件驱动布局，物理像素换算成逻辑像素后分配给外壳和网页。
4. **皮肤同步时机**：主窗口用 MutationObserver + 150ms debounce 推快照；外壳首次挂载时拉取，之后靠事件实时刷新。首次打开若主窗口尚未推过快照，外壳用内置 NCPD 默认值兜底。
5. **P0 验证未做**：简报（`D:\用户\工作区（WorkBuddy）\内置浏览器外壳技术方案简报.md`）建议先做最小 demo 验证 `add_child` 在本机可用——本框架直接落地，若真机失败需退回单窗口方案。

## 历史边界（单 WebView 版本，保留备查）

1. **登录需窗口内单独做一次**：内置窗口用独立用户数据目录，不与主窗口共享 Cookie。首次打开需在该窗口里登录 Nexus（邮箱 + 密码）。**第三方 OAuth 登录**（Google / Discord 等）会跳外部域名，按导航白名单被交给系统浏览器，登录态回不到内置窗口——所以务必用 Nexus 邮箱 + 密码登录。
2. 窗口未加入 `capabilities/default.json`，因此页面没有 Tauri IPC 权限——这是刻意的，浏览外部站点不需要任何本地能力。
3. 免费账号点「Mod Manager Download」仍走 Nexus 的慢速/验证流程，与系统浏览器行为一致；启动器只负责接管 `nxm://`。
4. 真机端到端（登录 → 点下载 → 任务条出现）需人工验收；自动化只覆盖导航白名单单测与主窗口冒烟。

## 相关代码

- `src-tauri/src/nexus_browser.rs`：窗口创建、导航白名单、标题/主题快照、9 条单测
- `src-tauri/src/lib.rs`：`open_nexus_browser` + 7 条外壳命令 + 2 条主题命令
- `src-tauri/capabilities/nexus-browser.json`：按 webview 只授 `nexus-shell`
- `src/lib/shellTheme.ts`：主窗口主题变量快照桥接（main.tsx 一次性挂载）
- `src/lib/api.ts`：`openNexusBrowser()`（浏览器预览回退 `window.open`）
- `src/components/NexusView.tsx`：工具栏「在 N 网浏览」主按钮
- `src/i18n/zh-CN.ts`：`nexus.browseInApp` / `browseInAppTitle` / `browseFailed`
