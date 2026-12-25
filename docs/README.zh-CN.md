# we-layerd（中文文档）

[English](../README.md)

面向 **Linux（Wayland 与 GNOME）**、**macOS（Apple Silicon）** 及 **Windows（x64 与 ARM64）** 的原生 Wallpaper Engine 运行时与桌面图形界面。`we-layerd` 无需 Wine 即可原生运行 **场景（Scene）**、**视频（Video）** 和 **网页（Web）** 壁纸，`we-gui` 提供创意工坊浏览下载、壁纸属性自定义和多屏管理界面。

## 截图

### 壁纸库

![we-gui 壁纸库](../screenshot/we-gui-library.png)

<table>
  <tr>
    <td><img src="../screenshot/scene-wallpaper.png" alt="在 Wayland 上运行的场景壁纸"></td>
    <td><img src="../screenshot/web-wallpaper.png" alt="在 Wayland 上运行的网页壁纸"></td>
  </tr>
  <tr>
    <td align="center">场景壁纸</td>
    <td align="center">网页壁纸</td>
  </tr>
</table>

## 支持平台与安装方式

| 平台 | 桌面环境 / 后端 | 推荐安装方式 |
| --- | --- | --- |
| **Arch Linux** | Wayland（`wlr-layer-shell`）/ GNOME | 使用仓库内置 [`PKGBUILD`](./BUILDING.zh-CN.md#arch-linux推荐-pkgbuild)（`makepkg -si`）构建并安装 |
| **Fedora 44 / 45** | Wayland / GNOME | 从 [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) 下载 `.rpm` 或[本地构建](./BUILDING.zh-CN.md#fedora-44-与-45) |
| **Ubuntu 24.04 / 26.04 LTS** | Wayland / GNOME | 从 [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) 下载 `.deb` 或[本地构建](./BUILDING.zh-CN.md#ubuntu-2404-与-2604-lts) |
| **Nix / NixOS** | Wayland / GNOME | 使用仓库 Flake（`nix build` / `nixosModules.default`），见[NixOS 说明](./BUILDING.zh-CN.md#nix--nixos) |
| **其他 Linux（x86_64）** | Wayland / GNOME / KDE Plasma 6 | 下载便携版 [AppImage](https://github.com/Aromatic05/we-layerd/releases)（GNOME 用户可执行 `--install-gnome-extension`，KDE Plasma 6 用户可执行 `--install-plasma-plugin`） |
| **macOS（Apple Silicon，13.0+）** | 原生 macOS（Metal/MoltenVK、AVFoundation、WKWebView） | 从 [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) 下载 `.dmg` 或[本地构建](./BUILDING.zh-CN.md#macosapple-silicon) |
| **Windows 10 / 11（x64 与 ARM64）** | 原生 Windows（Vulkan、Media Foundation、WebView2、Win11 24H2 DirectComposition） | 从 [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) 下载便携版 `.zip` |

> **GNOME 用户提示：** 安装后请在扩展管理器中启用随包提供的 `we-layerd@aromatic` 扩展（支持 GNOME 45–51），并重新登录会话。
>
> **KDE Plasma 6 用户提示：** 安装后请在桌面右键 **配置桌面和壁纸** 中选择随包提供的 **we-layerd**（`io.github.weLayerd.plasma`）壁纸插件，即可同时保留桌面图标、右键菜单、框选和交互式壁纸（AppImage 用户请先执行 `./we-layerd-*.AppImage --install-plasma-plugin`）。

## 快速上手

1. **安装 `we-layerd`**：使用上表对应平台的安装包，或按[构建与安装指南](./BUILDING.zh-CN.md)自行构建。
2. **启动图形界面**：
   ```bash
   we-gui
   ```
   macOS 用户直接打开 **WE Layerd.app**；Windows 用户解压发行版 `.zip` 后启动 **we-gui.exe**。
3. **选择并应用壁纸**：
   - `we-gui` 会自动探测本地 Steam / Wallpaper Engine 创意工坊目录。
   - 也可以在 Linux、macOS 或 Windows 上打开内置的 **创意工坊（Workshop）** 标签页直接搜索、订阅并下载壁纸（支持 Linux 本地 Steam 客户端托管，也支持内置独立的 Steam 扫码/账号密码登录，无需启动 Steam 客户端）。
   - 点击壁纸即可调整自定义属性并实时生效，无需手动重启后台守护进程。

> 普通用户无需手动编辑配置文件，`we-gui` 会自动维护 `~/.config/we-layerd/config.toml`。

## 核心功能

### 壁纸兼容性与创意工坊
- **原生运行 Scene、Video、Web 三类壁纸**，不依赖 Wine 或 X11 窗口捕获。
- **内置 Steam 创意工坊浏览与下载**：在 Linux、macOS 与 Windows 的 `we-gui` 内直接搜索、订阅、退订、点赞并下载创意工坊壁纸与场景共享资源 `assets/`（支持 Linux 本地 Steam 客户端与独立 Steam 登录两种模式）。
- **按壁纸保存自定义属性**：自动解析壁纸声明的开关、滑块、下拉选项、颜色、文本、文件和目录控件，支持可见属性搜索，切换壁纸时自动恢复独立配置。
- **适配大型壁纸库**：支持标题搜索、类型筛选与动态 GIF 预览。
- 完整的 Wallpaper Engine 特性、合成器、GPU 与 macOS 兼容情况见[兼容性矩阵](./COMPATIBILITY.zh-CN.md)。

### 多屏显示、播放控制与过渡动画
- **按显示器独立配置壁纸与播放列表**：每块屏幕可绑定不同壁纸或守护进程托管的播放列表（顺序、循环、随机、手动），重启后自动恢复播放进度。
- **多屏呈现模式**：在 layer-shell 合成器上支持 **独立（Independent）**、**克隆（Clone）** 与 **跨屏（Span）** 模式。
- **平滑过渡**：切换壁纸时支持可选的淡入淡出（Fade）动画。
- **精细画面与音频控制**：支持单壁纸帧率、全局帧率上限、播放速度、音量、静音、缩放模式（覆盖/适应/拉伸）、画面旋转（0°–270°）以及交互式鼠标事件转发。

### 智能自动化、应用规则与桌面联动
- **窗口与按应用规则**：窗口获得焦点、最大化或全屏时按屏幕自动静音或暂停；支持按应用覆写（`[[rules.apps]]`），可为透明终端放行或为重负载应用强制暂停。
- **电源与会话自适应**：使用电池或低电量时自动降帧、静音或暂停；锁屏或系统空闲时自动暂停。
- **智能场景（Smart Scenes）**：按时间段、**日出/日落（经纬度计算）**、星期、电源状态、**系统亮暗外观**及已连接显示器自动切换多屏方案，并在 `we-gui` 内提供离线模拟测试。
- **媒体与音频频谱**：向兼容壁纸提供 MPRIS 播放元数据（Linux）以及可选的 64 档双声道桌面音频频谱（Linux 使用 PipeWire/PulseAudio，macOS 使用 CoreAudio Process Tap，Windows 使用 WASAPI 回环采集）。
- **主题取色与外部 Hook**：壁纸或方案切换时可触发自定义脚本，支持自动提取主色调（`WE_LAYERD_BG_COLOR`、`WE_LAYERD_ACCENT_COLOR`、`WE_LAYERD_PALETTE`）联动桌面主题。

### 桌面体验与内置诊断
- **系统托盘与开机自启**：关闭 GUI 窗口后壁纸继续在后台运行，支持一键开关开机自启（Linux 使用 `systemd --user`；macOS 通过 `LaunchAgents` 启动菜单栏常驻应用，从菜单栏退出时会一并停止壁纸）。
- **内置诊断**：在 `we-gui` 的 **设置（Settings）** 侧边栏内直接查看守护进程实时状态、后端能力与 `we-layerd doctor` 自检结果。
- **中英双语界面**：支持简体中文与英文即时切换，自动跟随系统亮色/暗色外观。

## 运行要求

- **Linux**：Wayland 会话，使用支持 `wlr-layer-shell` 的合成器（niri、Hyprland、KDE Plasma、Sway 等）或启用随包扩展的 GNOME 45–51；网页壁纸 CEF helper 当前仅支持 x86_64。
- **macOS**：Apple Silicon 芯片，macOS 13.0 及以上（开启桌面音频频谱时会申请系统音频采集权限）。
- **Windows**：Windows 10 或 Windows 11（x64 或 ARM64），需要支持 Vulkan 的 GPU；网页壁纸依赖 Microsoft Edge WebView2 运行时（Windows 11 默认预装）。
- **壁纸资源**：拥有正版 Wallpaper Engine 的 Steam 账号（可在 `we-gui` 内按需下载创意工坊壁纸和场景共享资源 `assets/`），或本地已有的 Wallpaper Engine / 创意工坊目录。

## 文档导航

- [构建与安装](./BUILDING.zh-CN.md) — Arch `PKGBUILD`、Fedora RPM、Ubuntu DEB、NixOS、AppImage、macOS `.app`/`.dmg` 与源码构建
- [兼容性矩阵](./COMPATIBILITY.zh-CN.md) — Wallpaper Engine 特性、Wayland 合成器、GPU 与 macOS 支持情况
- [配置指南](./CONFIGURATION.zh-CN.md) — 常见场景配方与完整 `config.toml` 说明
- [命令行、守护进程与自启动](./ADVANCED.zh-CN.md) — IPC 控制、播放列表、配置方案、systemd 与 macOS LaunchAgents
- [故障排查](./TROUBLESHOOTING.zh-CN.md) — 按现象定位问题与内置诊断用法
- [架构说明](./ARCHITECTURE.md) — 工作区模块、多后端与运行时架构（英文）
- [English Documentation](../README.md)

## 许可证

`we-layerd` 项目代码采用 GNU 通用公共许可证第 2 版或（由使用者选择）任何后续版本（`GPL-2.0-or-later`），详见 [LICENSE](../LICENSE)。

[wallpaper-engine-renderer](../third_party/wallpaper-engine-renderer/LICENSE) 子模块及其他第三方组件仍保留其各自的上游许可证。
