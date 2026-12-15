# 命令行、守护进程与自启动

本文档介绍 `we-layerd` 的命令行控制、IPC 通信机制以及 Linux / macOS / Windows 开机自启动配置。

## 目录

- [IPC 通信与单实例锁](#ipc-通信与单实例锁)
- [开机自启动（Linux 与 macOS）](#开机自启动linux-与-macos)
- [CLI 命令参考](#cli-命令参考)
  - [启动与热更新配置](#启动与热更新配置)
  - [播放与运行时控制（`ctl`）](#播放与运行时控制ctl)
  - [播放列表与多屏方案](#播放列表与多屏方案)
  - [诊断与信息查看](#诊断与信息查看)

## IPC 通信与单实例锁

- **Linux**：控制 IPC 默认使用带 `SO_PEERCRED` 同用户校验的抽象 Unix 套接字（`we-layerd.control.<uid>`），并保留 `$XDG_RUNTIME_DIR/we-layerd/control.sock`（或 `~/.config/we-layerd/control.sock`，目录 `0700`、文件 `0600`）私有套接字回退。
- **macOS**：控制 IPC 使用 `~/.config/we-layerd/control.sock` 私有（`0700`/`0600`）Unix 域套接字，并启用 `getpeereid` 同用户校验。
- **Windows**：控制 IPC 使用仅限本机（`PIPE_REJECT_REMOTE_CLIENTS`）且仅授权当前用户 SID 的命名管道。
- 守护进程启动时会获取单实例锁；同一用户下重复启动会返回 `already running` 错误。

## 开机自启动（Linux 与 macOS）

### Linux（`systemd --user`）

原生安装包会安装 `we-layerd.service` 用户服务。可通过以下命令启用并立即启动：

```bash
systemctl --user enable --now we-layerd.service
```

服务会读取 `~/.config/we-layerd/config.toml`，自动恢复上次在 `we-gui` 中保存的壁纸、播放列表和多屏绑定。你也可以直接在 `we-gui` 的 **设置 → 行为 → 登录时启动壁纸** 中切换（AppImage 与本地编译会在 `~/.config/systemd/user/` 下生成对应 unit）。

关闭 `we-gui` 窗口不会停止由 systemd 或外部启动的守护进程。

### macOS（`LaunchAgents`）

在 `we-gui` 中切换 **设置 → 行为 → 登录时自动启动壁纸**，即可管理 `~/Library/LaunchAgents/` 下的菜单栏启动项：

- `io.github.aromatic05.we-gui.plist`（以 `--tray` 模式在菜单栏启动 `WE Layerd`，并自动恢复已保存的壁纸配置）

在 macOS 上，关闭主窗口后壁纸会继续在菜单栏常驻运行；通过菜单栏图标点击 **退出**（或 `⌘Q`）时会一并停止 `we-layerd`，不会遗留无托盘入口的后台进程。

## CLI 命令参考

### 启动与热更新配置

省略 `--config` 时，`run`、`doctor` 与 `print-config` 会自动加载默认配置文件（Linux/macOS 为 `~/.config/we-layerd/config.toml`，Windows 为 `%APPDATA%\we-layerd\config.toml`）。可在子命令前传入 `-v`/`--verbose` 或 `--log-level <trace|debug|info|warn|error>` 调整日志级别。

```bash
# 在前台启动守护进程（省略 --config 时自动读取默认配置）
we-layerd run
we-layerd -v run --config ~/.config/we-layerd/config.toml

# 使用更新后的配置重新配置正在运行的守护进程
we-layerd switch --config ~/.config/we-layerd/config.toml

# 仅热重载 [scenes] 与 [adaptive]，不中断当前播放与播放列表进度
we-layerd reload-scenes --config ~/.config/we-layerd/config.toml
```

### 播放与运行时控制（`ctl`）

```bash
we-layerd ctl status         # 查看守护进程、各屏幕、集成模块与智能场景实时状态（可加 --json）
we-layerd ctl pause          # 暂停播放（手动暂停不会被窗口规则解除）
we-layerd ctl resume         # 恢复播放
we-layerd ctl mute           # 实时全局静音（持久化到 <config>.runtime-mute）
we-layerd ctl unmute         # 实时取消静音
we-layerd ctl reload         # 重新加载当前配置
we-layerd ctl stop           # 停止正在运行的守护进程
```

### 播放列表与多屏方案

控制守护进程托管的播放列表，可用 `--output <输出名>` 定向控制单块屏幕：

```bash
we-layerd playlist play "Daily"
we-layerd playlist next
we-layerd playlist previous
we-layerd playlist stop

# 在多屏环境下仅控制指定显示器
we-layerd playlist play "Daily" --output DP-1
we-layerd playlist next --output DP-1
we-layerd playlist previous --output DP-1
we-layerd playlist stop --output DP-1
```

`playlist stop` 会停止自动轮播并保留当前正在播放的壁纸。守护进程重启后会自动恢复各屏幕的播放位置。

应用已保存的多屏方案（Profile）：

```bash
we-layerd profile apply "Work"
```

### 诊断与信息查看

```bash
# 运行环境、合成器、IPC、Hook、场景、渲染器与配置自检（有 ERR 时返回非零退出码）
we-layerd doctor
we-layerd doctor --json

# 以 TOML 或 JSON 输出最终生效的合并配置
we-layerd print-config
we-layerd print-config --json

# 以 JSON 列出检测到的显示器名称（加 --geometry 同时输出旋转后的逻辑尺寸）
we-layerd outputs
we-layerd outputs --geometry
```

完整的 `config.toml` 字段说明见 [CONFIGURATION.zh-CN.md](./CONFIGURATION.zh-CN.md)。
