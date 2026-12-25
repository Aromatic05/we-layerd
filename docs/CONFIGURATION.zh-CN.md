# 配置指南

> **大多数用户无需手写 `config.toml`。** 在 `we-gui` 中应用壁纸、编辑播放列表、配置自动化规则或调整设置时，GUI 会自动生成并维护 `~/.config/we-layerd/config.toml`。

如果你希望从模板开始手动配置：

```bash
mkdir -p ~/.config/we-layerd
cp config.example.toml ~/.config/we-layerd/config.toml
```

## 目录

- [常见场景配方](#常见场景配方)
  - [全屏游戏自动暂停，但给透明终端放行](#全屏游戏自动暂停但给透明终端放行)
  - [笔记本用电池降帧 + 锁屏与空闲暂停](#笔记本用电池降帧--锁屏与空闲暂停)
  - [随日出日落与系统明暗外观切换多屏方案](#随日出日落与系统明暗外观切换多屏方案)
  - [壁纸切换自动取色并联动桌面主题 Hook](#壁纸切换自动取色并联动桌面主题-hook)
  - [多屏克隆 / 跨屏与淡入淡出过渡](#多屏克隆--跨屏与淡入淡出过渡)
- [配置参考：`[renderer]`](#配置参考renderer)
- [配置参考：`[general]`](#配置参考general)
- [配置参考：`[integrations]` 与 `[rules]`](#配置参考integrations-与-rules)
- [配置参考：`[adaptive]`](#配置参考adaptive)
- [配置参考：`[outputs]` 与 `[profiles]`](#配置参考outputs-与-profiles)
- [配置参考：`[scenes]`（智能场景）](#配置参考scenes智能场景)
- [配置参考：`[playlists]`](#配置参考playlists)
- [配置参考：`[hooks]`](#配置参考hooks)

## 常见场景配方

### 全屏游戏自动暂停，但给透明终端放行

```toml
[rules]
focused = "keep"
maximized = "mute"
fullscreen = "pause"

# 透明终端不触发暂停或静音
[[rules.apps]]
app_id = "kitty"
when = "any"
action = "keep"

# 运行 Blender 时在所有屏幕上暂停壁纸
[[rules.apps]]
app_id = "blender"
when = "any"
action = "pause"
all_outputs = true
```

### 笔记本用电池降帧 + 锁屏与空闲暂停

```toml
[adaptive]
on_battery_fps = 24
on_battery = "keep"       # "keep"、"mute" 或 "pause"
low_battery_percent = 20
on_low_battery = "pause"
pause_on_lock = true
pause_on_idle_secs = 300
```

### 随日出日落与系统明暗外观切换多屏方案

```toml
[scenes]
latitude = 35.6762
longitude = 139.6503

[[scenes.rules]]
profile = "DayDesk"
start = "sunrise"
end = "sunset"
days = ["mon", "tue", "wed", "thu", "fri"]
power = "ac"
appearance = "light"
outputs = ["DP-1"]

[[scenes.rules]]
profile = "NightChill"
start = "sunset"
end = "sunrise"
appearance = "dark"
```

### 壁纸切换自动取色并联动桌面主题 Hook

```toml
[hooks]
extract_palette = true

[hooks.wallpaper_applied]
command = "~/.local/bin/we-theme-sync"
args = []
```

脚本会通过环境变量收到 `WE_LAYERD_BG_COLOR`、`WE_LAYERD_ACCENT_COLOR`、`WE_LAYERD_PALETTE`、`WE_LAYERD_PREVIEW` 和 `WE_LAYERD_TITLE`。

### 多屏克隆 / 跨屏与淡入淡出过渡

```toml
[general]
multi_output_mode = "span"  # "independent"、"clone" 或 "span"
transition = "fade"         # "none" 或 "fade"
transition_duration_ms = 400
```

## 配置参考：`[renderer]`

```toml
[renderer]
library_path = ""
source = "/path/to/Steam/steamapps/workshop/content/431960/<wallpaper-id>"
assets_path = "/path/to/Steam/steamapps/common/wallpaper_engine/assets"
cache_path = "~/.cache/we-layerd/renderer"
prefer_dmabuf = true
allow_shm_fallback = true
fps = 60
max_fps = 60
speed = 1.0
volume = 1.0
muted = false
msaa_samples = 1
options_json = '{}'
```

- `library_path`：留空会自动搜索（`~/.local/lib`、`/usr/lib`、macOS 应用包内 `Frameworks/`，以及 Windows 上 `we-layerd.exe` 同级目录），也可显式指定 `libwallpaper-engine-renderer.so` / `.dylib` / `wallpaper-engine-renderer.dll` 路径。
- `source`：默认壁纸的创意工坊项目目录（若 `[outputs]` 已为所有显示器指定绑定，可留空）。必须是壁纸目录，不能直接填视频文件。
- `assets_path`：Wallpaper Engine 的 `assets/` 目录路径。
- `fps` / `max_fps`：单壁纸目标帧率与全局帧率上限。
- `prefer_dmabuf` / `allow_shm_fallback`：Linux Wayland 呈现策略。通过 `linux-dmabuf` v4 surface feedback（向下兼容 v3）动态协商 `(fourcc, modifier)`；混合显卡或 PRIME offload 环境请保持 `allow_shm_fallback = true`。
- `msaa_samples`：渲染器 MSAA 采样数（如 `1`、`2`、`4`、`8`）。
- `options_json`：壁纸自定义用户属性的 JSON 字符串。

## 配置参考：`[general]`

```toml
[general]
backend = "auto"
# workshop_path = "/path/to/Steam/steamapps/workshop/content/431960"
interactive = true
input_mode = "direct"
show_fps = false
fps_report_interval_secs = 1
scale_mode = "cover"
multi_output_mode = "independent"
transition = "none"
transition_duration_ms = 400
force_scene_audio_loop = false
```

- `backend`：
  - `auto`（默认）：在 Windows 上自动启用原生 Windows 后端，在 macOS 上自动启用原生 macOS 后端，在 GNOME 会话下启用 GNOME 扩展后端，在 KDE 会话且已安装并选中 `io.github.weLayerd.plasma` 壁纸插件时自动启用原生 Plasma 6 后端，在其他 Wayland 合成器下启用 `wlr-layer-shell`。
  - `gnome` / `plasma` / `force_layer_shell`：Linux 下的显式强制选项。
  - `[plasma].socket_path`（可选）：自定义 Plasma 桥接 Unix `SOCK_SEQPACKET` 套接字路径（默认 `$XDG_RUNTIME_DIR/we-layerd-plasma.sock` 或环境变量 `WE_LAYERD_PLASMA_SOCKET`）。
- `workshop_path`：可选的自定义 Wallpaper Engine 创意工坊壁纸目录（用于覆盖自动 Steam 目录探测）。
- `interactive`：将鼠标移动、点击与滚轮事件转发给交互式壁纸。
- `input_mode`：`"direct"`（默认）或 `"background_proxy"`（用于 Niri 背景层输入代理）。
- `scale_mode`：`"cover"`、`"fit"` 或 `"stretch"`。
- `multi_output_mode`（layer-shell）：
  - `"independent"`（默认）：每块屏幕独立配置壁纸或播放列表。
  - `"clone"`：单一渲染实例镜像输出到所有屏幕。
  - `"span"`：单一渲染实例按屏幕布局坐标跨屏裁剪呈现。
- `transition` / `transition_duration_ms`（layer-shell）：`"none"`（默认）或 `"fade"`（淡入淡出）及过渡时长（毫秒）。
- `force_scene_audio_loop`：强制让场景壁纸中的单次音效循环播放，用于兼容部分壁纸。

## 配置参考：`[integrations]` 与 `[rules]`

```toml
[integrations]
media = true
audio_spectrum = false
audio_source = "@DEFAULT_MONITOR@"
audio_sample_rate = 48000
audio_update_hz = 30

[rules]
focused = "keep"
maximized = "keep"
fullscreen = "keep"
```

- `media`：将 MPRIS 媒体播放状态与曲目元数据转发给兼容的场景/网页壁纸（Linux）。
- `audio_spectrum`：可选开启 64 档双声道桌面音频频谱（Linux 使用 PipeWire/PulseAudio monitor，macOS 使用 CoreAudio Process Tap，Windows 使用 WASAPI 回环采集）。
- `focused` / `maximized` / `fullscreen`：按屏幕生效的窗口规则动作（`"keep"`、`"mute"`、`"pause"`）。规则暂停不会覆盖用户的手动暂停状态。
- `[[rules.apps]]`：按应用覆写规则（按顺序首次匹配生效）。支持匹配 `app_id`（Wayland `app_id` / GNOME `wm_class`）和/或 `title`（不区分大小写子串或 `*` 通配符），指定 `when`（`"any"`、`"focused"`、`"maximized"`、`"fullscreen"`）、`action`（`"keep"`、`"mute"`、`"pause"`）以及可选的 `all_outputs = true`。
- 运行时静音（`we-layerd ctl mute` / `unmute`）实时生效且不重启 worker，状态保存在同目录的 `<config>.runtime-mute` 文件中。

## 配置参考：`[adaptive]`

```toml
[adaptive]
on_battery_fps = 24
on_battery = "keep"
low_battery_percent = 20
on_low_battery = "pause"
pause_on_lock = true
pause_on_idle_secs = 300
```

- `on_battery_fps`：使用电池时动态限制渲染帧率，不重建渲染会话（同时受单壁纸 `fps` 与全局 `max_fps` 约束）。
- `on_battery` / `on_low_battery`：`"keep"`、`"mute"` 或 `"pause"`。设置了 `low_battery_percent` 时，`on_low_battery` 默认为 `"pause"`。
- `pause_on_lock`：系统锁屏时自动暂停渲染。
- `pause_on_idle_secs`：系统空闲超过指定秒数后自动暂停渲染。

## 配置参考：`[outputs]` 与 `[profiles]`

在 Wayland 上，显示器通过稳定的 `wl_output.name` 标识（可用 `we-layerd outputs` 查看）。每块屏幕只能绑定单张壁纸（`wallpaper_id` + `source`）**或**一个命名 `playlist`，不能同时指定。

```toml
[outputs."DP-1"]
wallpaper_id = "2222222222"
source = "/path/to/Steam/steamapps/workshop/content/431960/2222222222"

[outputs."HDMI-A-1"]
playlist = "Daily"
```

- **单一音频归属**：多屏运行时仅有一块屏幕负责播放音频（按输出名称排序的首个非静音屏幕），避免多屏同时叠加播放同一音轨。
- **命名方案（Profiles）**：保存的多屏布局存放在 `[profiles.definitions.<名称>]`，可通过 `we-gui`、`we-layerd profile apply <名称>` 或智能场景切换。

## 配置参考：`[scenes]`（智能场景）

智能场景在所有受支持的后端（Linux Wayland/GNOME、macOS 与 Windows）上按顺序评估 `[[scenes.rules]]`，自动应用首个匹配的已保存方案（Profile）：

```toml
[scenes]
enabled = true
latitude = 35.6762
longitude = 139.6503

[[scenes.rules]]
profile = "Work"
start = "sunrise+30"   # 支持 HH:MM、"sunrise"、"sunset" 及 ±分钟偏移
end = "sunset-15"
days = ["mon", "tue", "wed", "thu", "fri"]
power = "ac"           # "ac" 或 "battery"
appearance = "light"   # "light" 或 "dark"
outputs = ["DP-1"]
```

- **GUI 自动化编辑器**：在 `we-gui` 工具栏打开 **自动化（Automation）** 即可添加、排序、复制并离线模拟规则。保存时会发送 `we-layerd reload-scenes`，仅热重载 `[scenes]` 与 `[adaptive]`，不中断当前壁纸或播放列表。
- 手动切换壁纸或方案会保持生效，直到下一次场景切换条件触发或手动重置。

## 配置参考：`[playlists]`

```toml
[playlists]
active = "Daily"

[playlists.definitions.Daily]
mode = "repeat"              # "sequential"、"repeat"、"shuffle" 或 "manual"
default_duration_ms = 1800000

[[playlists.definitions.Daily.items]]
wallpaper_id = "1234567890"
source = "/path/to/Steam/steamapps/workshop/content/431960/1234567890"

[[playlists.definitions.Daily.items]]
wallpaper_id = "9876543210"
source = "/path/to/Steam/steamapps/workshop/content/431960/9876543210"
duration_ms = 300000
```

播放列表由守护进程托管（关闭 `we-gui` 后仍会按定时切图），且每块屏幕的当前播放位置会在守护进程重启后自动恢复。

## 配置参考：`[hooks]`

Hook 以异步方式执行，不会阻塞壁纸渲染：

```toml
[hooks]
extract_palette = true

[hooks.wallpaper_applied]
command = "~/.local/bin/we-theme-sync"
args = []

[hooks.profile_switched]
command = "~/.local/bin/we-profile-hook"
args = []
```

### Hook 可用的环境变量

| 变量名 | 适用事件 | 说明 |
| --- | --- | --- |
| `WE_LAYERD_EVENT` | 全部 | `"wallpaper_applied"` 或 `"profile_switched"` |
| `WE_LAYERD_OUTPUT` | `wallpaper_applied` | 输出名称（如 `DP-1`） |
| `WE_LAYERD_SOURCE` | `wallpaper_applied` | 壁纸目录路径 |
| `WE_LAYERD_WALLPAPER_ID` | `wallpaper_applied` | 创意工坊项目 ID（可用时提供） |
| `WE_LAYERD_TITLE` | `wallpaper_applied` | 来自 `project.json` 的壁纸标题 |
| `WE_LAYERD_TYPE` | `wallpaper_applied` | `scene`、`video` 或 `web` |
| `WE_LAYERD_PREVIEW` | `wallpaper_applied` | 预览图文件路径（可用时提供） |
| `WE_LAYERD_BACKEND` | `wallpaper_applied` | 当前后端名称 |
| `WE_LAYERD_GENERATION` | `wallpaper_applied` | 单调递增的应用代次编号 |
| `WE_LAYERD_BG_COLOR` | `wallpaper_applied`（`extract_palette = true`） | 提取的主背景色（`#rrggbb`） |
| `WE_LAYERD_ACCENT_COLOR` | `wallpaper_applied`（`extract_palette = true`） | 提取的主强调色（`#rrggbb`） |
| `WE_LAYERD_PALETTE` | `wallpaper_applied`（`extract_palette = true`） | 逗号分隔的调色板颜色（`#rrggbb,...`） |
| `WE_LAYERD_PROFILE` | `profile_switched` | 应用的方案名称 |
| `WE_LAYERD_TRIGGER` | `profile_switched` | `"manual"` 或 `"scene"` |
