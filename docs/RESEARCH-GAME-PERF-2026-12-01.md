# 调研简报 v2：通用游戏性能提升（不调画质）

日期 2026-12-01 · 用户反馈：不要调画质的预设；想要 Engine Oil 那种引擎级优化或通用方法。

---

## 1. 先纠错

我上一版说「Engine Oil 是闭源 CET Lua 改引擎内部变量，不在 ini」——**错了**。

实测与查证结果：
- Engine Oil（Nexus 23394，2025-11 更新，面向 2.3/2.5）本质是 **INI mod**，写 `engine/config/platform/pc/` 下的隐藏配置；
- Nexus 帖子用户实际讨论的键：`[ResourceLoaderThrottler]` 的 `DedicatedDecompressionMemoryBytes` / `FloodMinNonLoadingThreads` / `StreamMaxLoadingThreads` / `TrickleMaxLoadingThreads`；
- PCGamingWiki 长期验证的键：`[Streaming]` 的 `MaxNodesPerFrame` / `MinStreamingDistance`、`[RayTracing]` 的 buffer、`[MemoryPool]` 系列。

**但这些是作者私有预设，源码闭源**，我不能照搬数值；只能借鉴「写引擎 ini 隐藏键」这个公开思路。

## 2. 本机实测状态

游戏 `D:\04-Game\steamapps\common\Cyberpunk 2077`：

- `engine/config/platform/pc/` 只有 `platformgameplay.ini`(125B) 和 `rendering.ini`(44B)；
- `engine/config/base/*.ini` 几乎全空（LOD=30、ConfigVersion=2）;
- **没有**任何 streaming / memory / vram 键，也没有 `memory_pool_budgets.csv`；
- 装了 CET 和 `PerformanceFeatureToggles-ImGui` 等 mod，但没装 Engine Oil。

结论：**这些隐藏键目前完全没启用**——启动器生成一份带安全壳的引擎配置文件，是可行且有实际收益的。

## 3. 用户不要调画质 → 收敛到「引擎/系统级」

### 方案 C（推荐）：引擎流送/内存配置（INI，不碰画质）

在 `engine/config/platform/pc/` 生成独立文件 `cyberdeck-perf.ini`（不动原文件），写入公开可验证的键：

```
[Streaming]
MaxNodesPerFrame = 1800        ; 每帧流送节点上限（社区验证 1800 稳）
MinStreamingDistance = 50      ; 低于 50 会导致广告牌闪烁，不要更高

[ResourceLoaderThrottler]
DedicatedDecompressionMemoryBytes = 6291456  ; 解压内存 6MB（默认 1MB）
FloodMinNonLoadingThreads = 1
StreamMaxLoadingThreads = 3
TrickleMaxLoadingThreads = 3
```

- **不动任何画质/光追/纹理键**，符合用户诉求；
- 纯文本文件、游戏不认就忽略、删文件即卸载；
- 启动器登记 deployed_files + 一键回滚。

风险：这些值来自社区长期讨论，不同硬件效果不同；作者本人也说「没有普适答案」。所以默认给**保守档**，并提供说明让用户自行微调。

### 方案 D：通用系统级（与游戏无关，可独立做）

不碰游戏文件，启动游戏前后做：

1. **进程优先级/CPU 亲和性**：把 `Cyberpunk2077.exe` 设为高优先级（需管理员）；
2. **电源计划临时切「高性能」**，退出后恢复（需管理员）；
3. **清理着色器缓存提示**：检测 `%LOCALAPPDATA%\CD Projekt Red\Cyberpunk 2077\cache` 大小，过大时提示清理；
4. **启动前后台进程提示**：扫描常见抢资源进程（Chrome/Discord/RGB 软件）并提示，不自动杀。

这些是「通用游戏性能提高」的正解，且不碰画质、不碰游戏文件。

### 方案 E：内存优化（用户问的）

- 游戏内：`[Streaming]`/`[ResourceLoaderThrottler]` 的流送内存预算（方案 C 覆盖）；
- 系统层：Windows 工作集压缩、清空备用内存——**有风险，需管理员，不建议自动做**；
- 最稳妥：只在诊断页**检测和提示**（内存占用、页面文件、游戏是否 32bit），不动系统。

## 4. 我的建议

**做 C + D 的只读/受控组合**：
- C：生成 `cyberdeck-perf.ini`（保守值，可回滚，不碰画质）
- D1-D4：诊断页新增「系统性能」区块，只读检测 + 提示，不自动改系统
- 删掉刚做的 A+B 画质预设面板（用户明确不要）

## 5. 待确认

1. 是否按 C+D 做？
2. C 的 ini 键是否接受社区验证值（上面 4 组）？还是你希望先只做 D（纯系统检测，零游戏文件写入）？
