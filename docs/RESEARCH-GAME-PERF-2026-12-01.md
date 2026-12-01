# 调研简报：启动器接入「2077 游戏性能优化」（已实测本机）

日期 2026-12-01 · 用户已选 **A+B**，游戏路径 `D:\04-Game\steamapps\common\Cyberpunk 2077`

---

## 1. 实测发现的真实配置结构（关键）

| 文件 | 作用 | 实测结果 |
|---|---|---|
| `engine/config/base/*.ini` | 引擎基础配置 | 2.31 几乎全空（只有 LOD=30、ConfigVersion=2），**没有 stream/memory/vram 键** |
| `bin/x64/plugins/cyber_engine_tweaks/config.json` | CET 补丁开关 | 5 个真实开关：`disable_async_compute` / `disable_antialiasing` / `disable_vignette` / `disable_boundary_teleport` / `disable_win7_vsync`，当前全 false |
| `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\UserSettings.json` | **玩家实际设置值** | version 152，data 41 组，含 `/gameplay/performance`、`/graphics/presets`、`/graphics/advanced`、`/video/display` 等 |

**结论**：旧方案 ConfigOverhaulCyberpunk（2020，写 engine ini 隐藏键）在 2.31 上**完全失效**——那些键已不存在。2.3+ 的性能调校全在 `UserSettings.json` 的官方键里。

实测可用的关键键（当前值）：

- `/gameplay/performance`：`HDDMode=Auto`、`SlowHDD=False`、`CrowdDensity=High`
- `/graphics/presets`：`DLSS=Balanced`、`FrameGeneration=Off`、`TextureQuality=Medium`、`DRS_TargetFPS=65`、`ResolutionScaling=DLSS`
- `/graphics/raytracing`：`RayTracing=False`（全关）
- `/graphics/advanced`：`ScreenSpaceReflectionsQuality=Ultra`、`AmbientOcclusion=High`、`VolumetricCloudsQuality=Off`、`LODPreset=Medium`、`Anisotropy=16`
- `/video/display`：`MaximumFPS_OnOff=False`、`MaximumFPS_Value=60`、`ReflexMode=Enabled`

## 2. 内存优化：游戏层 vs 系统层

**游戏层（B 可安全写入的官方键）**：
- `HDDMode` → SSD 模式（减少流送卡顿，SSD 必备）
- `TextureQuality` → 显存/内存占用大头
- `CrowdDensity` → CPU/内存压力
- `DRS_*` → 动态分辨率稳帧

**不能做的**：Engine Oil 那类"流送预算 / VRAM cache / CPU 线程"是 CET Lua 通过 `GameOptions` 改引擎内部变量，**不在 ini 也不在 UserSettings.json 里**，闭源且风险高，不碰。

**系统层（另议）**：启动前清理后台进程 / 清理备用内存，属于系统操作，有风险，需要单独方案；本次不做。

## 3. 实现范围（A + B）

### A. 性能体检（只读）
- 新诊断页区块「游戏性能」：从 `UserSettings.json` 读取上述实际值，展示为表。
- 按当前值给**说明和风险提示**（如 `HDDMode=Auto` 在 SSD 上建议 SSD 模式；`RayTracing=True` 且显存不足会卡）。
- 零写入、零破坏。

### B. 性能预设（受控写入）
- 2 档预设 + 恢复默认：
  - **流畅优先**：`HDDMode=SSD`、DRS 开 + 目标 60、`TextureQuality=Medium`、`CrowdDensity=Medium`、光追全关、SSR/Volumetric 降到 Medium
  - **画质优先**：恢复当前官方推荐（或用户自定义基线）
- 安全壳（复用 `modsettings.rs` 成熟模式）：
  - 路径白名单（只读 `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\UserSettings.json`）
  - 拒符号链接、限文件大小
  - **写前自动备份 `.bak`，一键回滚**
  - 只 patch 目标 key、不整文件覆盖、不动 `version` 和其他组
  - 游戏版本不符 → 拒绝写
- 前端：明确提示"需重启游戏生效""可随时回滚"。

### 明确不做
- CET 运行时 hook / overlay（撞项目红线）
- 引擎内部隐藏变量 / 闭源 tweak mod 的键（不可验证）
- 系统进程清理 / 内存压缩（另议）

## 4. 待确认

方案已按用户选定 A+B 定稿；**本次不新增依赖**，复用 `serde_json` + 现有安全壳模式。若无异议即开始实现。
