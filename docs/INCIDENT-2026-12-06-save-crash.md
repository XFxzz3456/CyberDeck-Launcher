# 事故复盘：2.5 存档闪退与 mod 残留清理（2026-12-06）

## 现象

用户报告《赛博朋克 2077》存档无法读取：主菜单点「继续」提示「存档数据损坏，无法读取」；手动选 37 小时档能加载但进游戏后闪退。用户以为 mod 已「全部关闭」（Vortex 开关全灰），但游戏里 mod 仍在生效。

## 真因（两层）

### 1. 存档版本不匹配（115 小时档）

`ManualSave-4` 是 **2.5 格式**（`saveVersion=277 / gameVersion=2500 / buildPatch=2.5`），而当时游戏是 **2.31**（只认 269/2310）。2.5 → 2.31 属降级，存档头直接被拒。其余 27 个档全是 2310，正常。

### 2. 场景实体 + mod 依赖残留（37 小时档）

`ManualSave-10`（Corporate 46 级 37.1h）本身是 2.31 完整格式，能加载。`CrashInfo.json` 显示每次崩溃坐标完全相同：`X=-268.24 / Y=-914.77`，崩溃在 `PlayerManager/Tick`，读 `0xFFFFFFFFFFFFFFFF`。存档内 `ScriptableSystemsContainer`（647KB）里有 Virtual Atelier（`AtelierDelivery.*`）、EquipmentEx、Phoenicia 的持久化数据，`PersistencySystem2`（9.7MB）内有 `VirtualAtelier` 引用——存档依赖的 mod 环境已被拆除。

**关键根因（最后才找到）**：`engine/config/base/scripts.ini` 被 TFPC 等 mod 改成 `EnableCompilation = "true"`。mod 全清后游戏仍尝试走脚本编译流程，`PlayerManager/Tick` 读到无效玩家实体 → 崩溃。改回原版 `false` 后新游戏和存档都正常。

### 3. Vortex 反复重新部署

清理 indirection：早期把 mod 文件**手动移出**到游戏目录内的 `_CLEAN_20261201`。Vortex 把该目录当成游戏文件扫进快照（578 条 `_CLEAN_` 路径），点「应用」时反而把 mod 重新部署回去。正确做法是用 Vortex 自己的「清除部署 (Purge)」，或先彻底退出 Vortex 再移文件。

## 走过的错误假设

1. **「mod 物品残留导致崩溃」**——做了存档二进制解析（CyberCAT 格式：VASC 头 + FZLC 块表 + EDON 节点表），比对 tweakdb 哈希替换了 824 件 mod 物品。无效。崩溃坐标与物品无关。
2. **「位置上的 mod 实体」**——把玩家坐标从 `(-268,-914)` 改到公寓 `(−1170,1290)` 再到荒野 `(−2000,-2000)`。无效。崩溃点上报仍是原坐标，说明是加载阶段而非场景实体。
3. **「ScriptableSystemsContainer 里的 mod 系统状态」**——把 647KB 容器整体清零。无效，且会丢原版 system 数据。
4. **「r6/cache 是 mod 缓存，可以整个删」**——删后游戏报「脚本文件损坏」。实际上 `final.redscripts`、`tweakdb.bin` 是原版必需，Steam 验证会重建。
5. **「Vortex 开关关了就没 mod」**——开关关闭只是标记，必须点「应用」；且手动移动文件会污染 Vortex 快照，导致反向部署。

## 代价 / 新约束

- 花数小时手工解析存档格式，最后证明存档本身无需修改。
- 游戏从 2.31 被 Steam 验证升级到 2.5（验证时分支设置为最新），这是意外的版本切换。
- 所有备份与隔离文件在 `D:\Cyberpunk-Mods-Backup-20261201\`（可逆，未删除）。
- 测试存档 12/13/15/16/17 已移至 `D:\Cyberpunk-Mods-Backup-20261201\test-saves\`。

## 下次第一步查什么

1. `CrashInfo.json` 的 `crashPatch` 与存档 `metadata.9.json` 的 `buildPatch` / `gameVersion` 是否一致——版本不符优先。
2. `engine/config/base/scripts.ini` 的 `EnableCompilation`——**mod 全清后必须为 false**，这是本次真凶。
3. 游戏目录 `bin/x64/version.dll`、`winmm.dll`、`global.ini`、`red4ext/red4ext.dll`——mod 加载器代理，清理 mod 必须一并移走。
4. Vortex 用户：先退出 Vortex 再动游戏目录文件；快照在 `%APPDATA%\Vortex\cyberpunk2077\snapshots\snapshot.json`，含 `_CLEAN_` 这类自建目录条目说明快照被污染。
5. 不要用「手动移文件」代替 Vortex 的 Purge。

## 存档格式备忘（供以后参考）

- `VASC` + u32 saveVersion + u32 gameVersion + byte padding + u32 clock + u32 date + u32 archiveVersion（25 字节头）
- `FZLC` + u32 块数 + N×(offset, compressedSize, decompressedSize) 表，512 项固定
- 块：`4ZLX` + u32 decompressedSize + LZ4 block 数据
- 尾部：`EDON` + 节点表(packedString 名字 + nextId + childId + offset + size) + u32 infoStart + `ENOD`
- packedInt/packedString 编码见 CyberCAT `ExtensionMethods.cs`（高位为符号/续位，1 字节低 6 位首段）

## 验证结果

- 修复 `scripts.ini` 后：新游戏跳过开场动画正常；37 小时档能正常读取。
- 当前存档已推进到 `ManualSave-21`（Corporate 49 级 40.4h，2026-12-06 01:10），持续正常。
- 游戏版本 2.5，build `3.0.5813403`。
