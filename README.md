# CyberDeck Launcher

专为《赛博朋克 2077》设计的 Windows 模组启动器。管理模组、调整加载顺序、定位冲突，也可以直接启动游戏。

**v1.10.2 · 当前源码版本**

**[下载启动器](https://github.com/XFxzz3456/CyberDeck-Launcher/releases/latest)** · Windows 10 / 11 x64 · [更新记录](CHANGELOG.md) · [问题反馈](https://github.com/XFxzz3456/CyberDeck-Launcher/issues)

![CyberDeck Launcher 模组库](docs/screenshots/library.png)

## 快速开始

1. 从 Releases 下载便携 ZIP，完整解压到可写目录后运行启动器。也可以选择 Windows 安装包。
2. 在「设置」中选择游戏根目录。可以导入 ZIP、7z、RAR，也可以扫描已安装的模组。RAR 解压需要本机的 7-Zip 或 WinRAR。
3. 在模组库启用需要的模组，再检查冲突和加载顺序。便携版数据保存在同级的 `cyberdeck-data` 目录，升级时请保留。

## 核心功能

| 功能 | 可以做什么 |
| --- | --- |
| 模组库 | 导入、启停、切换同一模组的不同版本，按播放集保存启用状态和加载顺序。 |
| 部署与诊断 | 检查前置框架、文件冲突和游戏日志，调整 Archive 加载顺序，查看环境快照。 |
| Nexus 下载 | 在启动器内发现和浏览模组。Premium 支持直接下载入库，免费账号按 Nexus 网页流程确认后可通过 `nxm://` 交给启动器。发现页通过个人 API Key 连接。 |
| 整合包 | 导入 Nexus Collections；用 `.cdlist` 分享模组清单，或用 `.cdpack` 导出包含模组文件的完整包。 |
| 模组汉化 | 预览可识别的文本、复用词表、生成和撤销汉化覆盖层。归档内文本需要 WolvenKit，动态生成的游戏菜单须实机核对。 |

## 开发进度

内置 Nexus 浏览器支持键盘切换和关闭标签。冲突中心先显示涉及的模组与处理操作，下载中心集中查看导入和部署等任务。公开下载以 Releases 为准，发现页仍通过个人 API Key 连接 Nexus。

## 开发与许可

项目使用 Tauri、React、TypeScript 和 Rust。构建和测试说明见 [项目指南](AGENTS.md)，结构说明见 [架构文档](docs/ARCHITECTURE.md)。

代码采用 [MIT 许可](LICENSE)。本项目与 CD Projekt Red、Nexus Mods 和 Vortex 无隶属关系。
