# 故障排查指南

遇到问题时，建议先通过内置诊断定位原因，再按对应现象排查。

## 目录

- [第一步：查看内置诊断](#第一步查看内置诊断)
- [黑屏或没有显示壁纸](#黑屏或没有显示壁纸)
- [无法加载渲染器动态库](#无法加载渲染器动态库)
- [网页壁纸异常或黑屏（Linux CEF）](#网页壁纸异常或黑屏linux-cef)
- [没有声音或音频频谱不动](#没有声音或音频频谱不动)
- [内置 Steam 创意工坊无法连接或下载](#内置-steam-创意工坊无法连接或下载)
- [GNOME 桌面相关问题](#gnome-桌面相关问题)
- [DMA-BUF 与混合显卡 / PRIME 问题](#dma-buf-与混合显卡--prime-问题)
- [`we-layerd ctl` 无法连接到守护进程](#we-layerd-ctl-无法连接到守护进程)

## 第一步：查看内置诊断

1. **在 `we-gui` 中**：打开 **设置（⚙ 设置）** 侧边栏，滚动到 **环境自检** 与 **渲染器诊断** 区域，即可查看守护进程实时状态、当前后端、各屏幕错误信息及 `we-layerd doctor` 输出。
2. **在终端中**：
   ```bash
   we-layerd doctor                 # 默认读取 ~/.config/we-layerd/config.toml（可加 --json 输出 JSON）
   we-layerd ctl status             # 可加 --json 输出 JSON
   ```
   当存在任意 `ERR` 自检项时 `we-layerd doctor` 会返回非零退出码。重点关注输出中的 `phase`、`last_error`、`renderer_version`、`output_count` 以及 `[integration_runtime]`。

## 黑屏或没有显示壁纸

- 确认 `renderer.source` 指向真实的创意工坊壁纸目录（包含 `project.json`），而不是单个视频文件。
- 确认 `renderer.assets_path` 指向 Wallpaper Engine 的 `assets/` 目录。
- 在 Linux Wayland 上，确认合成器支持 `zwlr_layer_shell_v1`（GNOME 用户请确认已启用随包扩展）。
- 若 `we-layerd doctor` 报告 `ERR global wl_compositor` 或 `ERR global zwlr_layer_shell_v1`，说明当前会话不支持 layer-shell。
- 若报告 `WARN global wp_viewporter` 或 `WARN global wp_fractional_scale_manager_v1`，壁纸仍可运行，但分数缩放体验会受限。

## 无法加载渲染器动态库

`we-layerd` 按以下顺序查找渲染器库：

1. `config.toml` 中的 `renderer.library_path`
2. macOS `.app` 应用包内的 `Frameworks/libwallpaper-engine-renderer.dylib`，或 Windows 上与 `we-layerd.exe` 同级的 `wallpaper-engine-renderer.dll`
3. `~/.local/lib/libwallpaper-engine-renderer.so`
4. `/usr/lib/libwallpaper-engine-renderer.so` 及系统默认库路径

如果是自行源码编译，请确认子模块已初始化并完成编译：

```bash
cd we-layerd
git submodule update --init --recursive
cargo build --locked --workspace --release
```

## 网页壁纸异常或黑屏（Linux CEF）

- Linux 的 CEF 网页壁纸 helper（`we-cef-helper`）当前仅支持 **Linux `x86_64`**。
- 在 AMD 显卡 + CEF 156+ 环境下，运行时会自动为 CEF GPU 子进程附加 `AMD_DEBUG=nodcc`。
- 若合成器/驱动缺少兼容的 DRM modifier 或加速帧超时，渲染器会自动重启 CEF 并回退到 CPU `OnPaint` / SHM 模式。请保持 `renderer.allow_shm_fallback = true`。

## 没有声音或音频频谱不动

- **多屏音频机制**：为避免多块屏幕同时叠加播放同一音轨，多屏模式下仅有一块屏幕负责播放音频（按输出名称排序的首个非静音屏幕）。
- **运行时静音**：查看 `we-layerd ctl status` 中的 `[integration_runtime].manual_muted`。若处于静音状态，执行 `we-layerd ctl unmute` 或删除配置文件旁的 `<config>.runtime-mute`。
- **Linux 音频频谱**：需要开启 `integrations.audio_spectrum = true`，且系统具备可用的 PipeWire/PulseAudio monitor（默认 `@DEFAULT_MONITOR@`）。
- **macOS 音频频谱**：基于 CoreAudio Process Tap。首次开启时请在系统弹窗中授予 **系统音频录制（System Audio Recording）** 权限（或前往 **系统设置 → 隐私与安全性 → 录屏与系统录音** 开启），然后重启应用。
- **Windows 音频频谱**：基于默认播放设备的 WASAPI 回环采集。

## 内置 Steam 创意工坊无法连接或下载

- 内置创意工坊功能（`we-workshop-helper`）同时支持 **Linux**、**macOS** 与 **Windows**：
  - **独立模式（Windows、macOS 以及未运行 Steam 客户端的 Linux）**：在 `we-gui` 内通过 Steam 二维码或账号密码直接登录。密码不会被保存，会话刷新令牌保存在系统钥匙串中（可用时），Steam Guard 设备认证数据缓存在用户缓存目录中；下载创意工坊壁纸或场景共享资源 `assets/` 需要该 Steam 账号已拥有正版 Wallpaper Engine（`431960`）。
  - **本地 Steam 客户端模式（Linux）**：本地 Steam 运行时自动接管。若提示找不到 `libsteam_api.so`，请确认已安装 Steam，或通过环境变量指定：`WE_STEAM_API_PATH=/path/to/libsteam_api.so`。
- 若登录过期或 Steam Guard 验证超时，请退出登录或重新打开登录弹窗重试。

## GNOME 桌面相关问题

- 确认随包扩展 `we-layerd@aromatic` 已安装在 `~/.local/share/gnome-shell/extensions/` 或 `/usr/share/gnome-shell/extensions/`，并在扩展管理器中启用（支持 GNOME Shell 45–51）。
- AppImage 用户可通过 `./we-layerd-*.AppImage --install-gnome-extension` 一键安装。
- 首次启用扩展后请注销并重新登录。
- 保持 `general.backend = "auto"`（或 `"gnome"`）。

## KDE Plasma 6 桌面相关问题

- 在 KDE Plasma（KWin）下，`wlr-layer-shell` 背景层会盖住 Plasma 桌面图标（`FolderView`）。请改用随包提供的原生 KDE Plasma 6 壁纸插件（`io.github.weLayerd.plasma`），即可同时保留桌面图标、右键菜单、框选和交互式壁纸。
- 确认插件已安装在 `/usr/share/plasma/wallpapers/io.github.weLayerd.plasma/` 或 `~/.local/share/plasma/wallpapers/io.github.weLayerd.plasma/`（AppImage 用户可执行 `./we-layerd-*.AppImage --install-plasma-plugin` 一键安装，源码用户可执行 `contrib/plasma-wallpaper-plugin/install.sh`）。
- 桌面右键 → **配置桌面和壁纸** → 壁纸类型选择 **we-layerd**，并保持 `general.backend = "auto"`（或设为 `"plasma"`）。
- 可运行 `we-layerd doctor` 检查 `plasma_plugin`、`plasma_wallpaper_selected` 与 `plasma_socket`。

## DMA-BUF 与混合显卡 / PRIME 问题

- 保持 `renderer.prefer_dmabuf = true` 与 `renderer.allow_shm_fallback = true`。
- 在 `we-layerd ctl status` 中检查 `dmabuf_formats_known` 和 `dmabuf_format_count`。
- 混合显卡 / PRIME offload 笔记本必须保留 SHM 回退，运行时会自动切换。

## `we-layerd ctl` 无法连接到守护进程

请检查：
- 守护进程是否正在运行（`pgrep -a we-layerd` 或 `systemctl --user status we-layerd.service`）。
- Linux 下当前终端的 `XDG_RUNTIME_DIR` 是否与图形会话一致。
- 执行 `we-layerd ctl` 的用户与运行守护进程的用户是否相同。
