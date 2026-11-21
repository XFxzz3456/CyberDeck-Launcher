# Bug 与质量审查报告 — 2026-11-20（第 3 次例行审查）

- **对象**：CyberDeck Launcher v1.9.0（本地 HEAD，含 1.8.4 `d83ea97` 之后 15 个提交）
- **范围**：Rust 后端（`src-tauri/src/` 57 文件）+ React 前端（`src/`）+ 依赖面
- **方法**：cargo check / tsc --noEmit / pnpm audit --prod / cargo audit（首次安装成功）+ 人工抽查

## 结论速览

| 等级 | 数量 | 明细 |
|------|------|------|
| Critical | 0 | — |
| High | 0 | — |
| Medium | 2 | M1 zip 依赖告警、M2 sevenz-rust 依赖告警 |
| Low | 4 | L1 unmaintained 告警、L2 expect 增量、L3 yank 核验未完成、L4 记录项 |

**较上次（2026-11-13，8 项）全部遗留已核销**：
- 上次 High H1（`nxm.rs` percent_decode 多字节切片 panic）→ **已修复**：`nxm.rs:129-152` 改用 `str::get()` + ASCII hexdigit 过滤，含回归测试 `nxm_tests.rs:212 percent_decode_multibyte_does_not_panic`。
- 上次 Medium M1（`run_pre_command` 经 `cmd /C` 执行任意命令）→ **已加固**：`SettingsView.tsx:2044-2056` 保存时二次确认对话框（DangerConfirmModal，回显完整命令 + 风险说明），`zh-CN.ts:2047-2052` 配套警示文案。

## Medium

### M1 — zip 2.6.1 命中 6 条 RUSTSEC（含 1 条 Critical 9.1），需规划升级
- **位置**：`src-tauri/Cargo.lock`（zip 2.6.1）；使用点 `installer.rs:144 extract_zip`、`pack.rs:806/987`
- **告警**：RUSTSEC-2026-0367（7.3 SUID 保留）、0368（符号链接逃逸）、**0369（9.1 经符号链接应用 Unix 权限）**、0429（7.5 符号链接大声明条目致 abort）、0545（6.5 AES 认证码绕过）、0548（local-header 名与中央目录不一致）
- **可达性核验**：**应用层均不可达**。项目未调用漏洞 API `ZipArchive::extract`/`ZipStreamReader::extract`，而是手写逐条解压：`enclosed_name()` 拒绝穿越（installer.rs:207）、unix_mode 判 0o120000 拒绝符号链接（installer.rs:197-206）、`safe_join` 二次兜底（installer.rs:231）、条目数/8GB 体积上限。且多条告警仅影响 Unix（本项目为 Windows 专用）。
- **修复建议**：升级到 zip ≥9.0.0（注意 2.x→9.x 为破坏性 API 变更，`SimpleFileOptions`/写入接口需适配）；若暂不升，保持「不使用 extract() 家族 API」为硬约定并写入 code review 检查项。

### M2 — sevenz-rust 0.6.1：高危路径穿越 + 已停止维护，无上游修复
- **位置**：`src-tauri/Cargo.lock`（sevenz-rust 0.6.1）；使用点 `installer.rs:252 extract_7z`
- **告警**：RUSTSEC-2026-0245（**8.3**，`decompress_impl` 任意文件写）+ RUSTSEC-2026-0246（unmaintained），两者均无修复版本
- **可达性核验**：漏洞函数（`decompress`/`decompress_archive_file` 便捷封装）**未被调用**。项目走 `SevenZReader::for_each_entries` 手写解压：`safe_join` 拒绝 `..` 与盘符（installer.rs:321 + store.rs:305-319）、`windows_attributes & 0x400` 拒绝符号链接/重解析点（installer.rs:276-281）、双重遍历（先列名后写盘）防外部解压器越界。
- **修复建议**：中期迁移 —— 评估社区 fork `sevenz-rust2`，或统一改走外部 7z 工具（项目已有 `list_archive_entries` 外部工具链先例，installer.rs:342）。迁移前维持现有护栏不放松。

## Low

### L1 — 一批 unmaintained/unsound 告警，多为 Linux 侧传递依赖
- chrono 0.4.45（RUSTSEC-2026-0543 unmaintained）、proc-macro-error 1.0.4（RUSTSEC-2024-0370）、zbus 系（zvariant/zvariant_derive/zbus_names，RUSTSEC-2026-0370/0371/0372）、glib 0.18.5（RUSTSEC-2024-0429 unsound）、rustix 1.1.5（RUSTSEC-2026-0486 unsound，可升 ≥1.1.6）
- **评估**：glib/zbus/zvariant 仅进 Linux 构建图，Windows 产物不受影响。chrono 为直接依赖且 unmaintained，长期可评估迁移（`time`/`jiff`），非紧急。
- **建议**：在 Cargo.toml 配置 `[advisories]` 忽略清单（audit.toml）标注已知豁免，避免噪音掩盖新增告警；rustix 随依赖升级自然解决。

### L2 — 生产 `expect` 由 5 处增至 8 处（均有护栏理由）
- `ai.rs:370/373`（2 条编译期静态正则）、`ailoc_full.rs:324/327/342/347`（4 条静态正则）、`ai.rs:695`（`last_mut()` 前有 `merged.last()` 判定）、`loadsort.rs:458`（不变量 total>0）
- **建议**：维持现有口径——每处 expect 必须注释护栏理由；静态正则可考虑 `once_cell`/`LazyLock` 统一（现状编译期常量亦可接受）。

### L3 — cargo audit 的 yank 状态核验因 registry 网络超时未完成
- 输出出现 4 次 `couldn't check if the package is yanked`（含上次已见告警 async-executor 1.14.0 yanked）。
- **建议**：网络恢复后复跑 `cargo audit` 确认 yank 清单；yank 本身不构成漏洞，仅影响可复现构建审计。

### L4 — 记录项：`TODO/FIXME` 扫描仅 1 处命中且非缺陷
- `ai.rs:1920`：AI 提示词内的「不要输出 TODO 注释」指令文本，非代码遗留。生产代码 TODO/FIXME/HACK = 0。

## 专项核查结果（均通过）

- **cargo check**：0 警告（2m14s，dev profile）。
- **tsc --noEmit**：0 错误。
- **pnpm audit --prod**：无已知漏洞。
- **生产 `unwrap()`**：0 处（仅测试代码与文档注释）。
- **panic 面**：`panic="abort"`（Cargo.toml:76）下已确认 nxm 协议解析不再有切片 panic 风险；本轮未发现新的可远程触达 panic 路径。
- **Tauri 命令注入面**：生产代码仅 2 处进程创建——`game.rs:1085 run_pre_command`（用户显式配置 + 保存二次确认）与 `lib.rs:2039 suggest_staging_dir`（PowerShell 常量查询串，`-NoProfile -NonInteractive`，无用户输入拼接）。均合规。
- **路径穿越防护**：`safe_join`/`is_within`/`sanitize` 覆盖 9 个文件（adopt/aifix/ailoc*/backup/installer/lib/store/wolvenkit），ailabel 等含穿越单测；本轮新增的 ailoc_full 部署路径走 `safe_join`（ailoc_full.rs:952/999）。
- **前端监听器/定时器**：抽查 13 个文件 add/remove 全对称（App.tsx 4 处 listener 均有 cleanup；两个 setInterval 均清理；escLayer 栈式仲裁正确；mock.ts 定时器有 stop 管理）。
- **XSS/注入**：`dangerouslySetInnerHTML`/`innerHTML=`/`eval`/`new Function` 0 命中；CSP 严格（`script-src 'self'`，tauri.conf.json:15）。
- **API Key 处理**：前端仅作受控输入，经 invoke 交后端 DPAPI 加密存储（secret.rs），不落 localStorage。

## 无法访问项 / 错误报告

- 无文件访问失败。
- 初次用 `npx tsc` 因项目未直装 typescript 到全局而失败，改用 `pnpm exec tsc --noEmit` 成功（环境问题，非项目缺陷）。
- cargo-audit 本机原本未安装（连续 3 次缺位），本次已安装 v0.23.0 并完成扫描，后续审查可直接复用。
