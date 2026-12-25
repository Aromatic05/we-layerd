# Configuration Guide

> **Most users do not need to edit `config.toml` manually.** `we-gui` automatically creates and maintains `~/.config/we-layerd/config.toml` when you apply wallpapers, edit playlists, configure Automation rules, or change settings.

To start a manual configuration from scratch:

```bash
mkdir -p ~/.config/we-layerd
cp config.example.toml ~/.config/we-layerd/config.toml
```

## Table of Contents

- [Common Recipes](#common-recipes)
  - [Pause on Fullscreen Apps, Exempt a Terminal](#pause-on-fullscreen-apps-exempt-a-terminal)
  - [Laptop Battery Saving, Lock & Idle Pause](#laptop-battery-saving-lock--idle-pause)
  - [Sunrise/Sunset & Light/Dark Smart Scenes](#sunrisesunset--lightdark-smart-scenes)
  - [Desktop Theme Sync Hook with Palette Extraction](#desktop-theme-sync-hook-with-palette-extraction)
  - [Multi-Monitor Clone / Span & Fade Transitions](#multi-monitor-clone--span--fade-transitions)
- [Reference: `[renderer]`](#reference-renderer)
- [Reference: `[general]`](#reference-general)
- [Reference: `[integrations]` and `[rules]`](#reference-integrations-and-rules)
- [Reference: `[adaptive]`](#reference-adaptive)
- [Reference: `[outputs]` and `[profiles]`](#reference-outputs-and-profiles)
- [Reference: `[scenes]` (Smart Scenes)](#reference-scenes-smart-scenes)
- [Reference: `[playlists]`](#reference-playlists)
- [Reference: `[hooks]`](#reference-hooks)

## Common Recipes

### Pause on Fullscreen Apps, Exempt a Terminal

```toml
[rules]
focused = "keep"
maximized = "mute"
fullscreen = "pause"

# Keep wallpaper running behind a transparent terminal
[[rules.apps]]
app_id = "kitty"
when = "any"
action = "keep"

# Always pause on every display while Blender is open
[[rules.apps]]
app_id = "blender"
when = "any"
action = "pause"
all_outputs = true
```

### Laptop Battery Saving, Lock & Idle Pause

```toml
[adaptive]
on_battery_fps = 24
on_battery = "keep"       # "keep", "mute", or "pause"
low_battery_percent = 20
on_low_battery = "pause"
pause_on_lock = true
pause_on_idle_secs = 300
```

### Sunrise/Sunset & Light/Dark Smart Scenes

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

### Desktop Theme Sync Hook with Palette Extraction

```toml
[hooks]
extract_palette = true

[hooks.wallpaper_applied]
command = "~/.local/bin/we-theme-sync"
args = []
```

Your script receives `WE_LAYERD_BG_COLOR`, `WE_LAYERD_ACCENT_COLOR`, `WE_LAYERD_PALETTE`, `WE_LAYERD_PREVIEW`, and `WE_LAYERD_TITLE` as environment variables.

### Multi-Monitor Clone / Span & Fade Transitions

```toml
[general]
multi_output_mode = "span"  # "independent", "clone", or "span"
transition = "fade"         # "none" or "fade"
transition_duration_ms = 400
```

## Reference: `[renderer]`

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

- `library_path`: leave empty for automatic lookup (`~/.local/lib`, `/usr/lib`, app bundle `Frameworks/` on macOS, or alongside `we-layerd.exe` on Windows), or point to an explicit `libwallpaper-engine-renderer.so` / `.dylib` / `wallpaper-engine-renderer.dll`.
- `source`: default Workshop item directory (may be empty when `[outputs]` bindings cover all monitors). Must be a wallpaper directory, not a standalone video file.
- `assets_path`: path to Wallpaper Engine's `assets/` directory.
- `fps` / `max_fps`: per-wallpaper target FPS and global upper bound.
- `prefer_dmabuf` / `allow_shm_fallback`: Linux Wayland presentation policy. `linux-dmabuf` v4 surface feedback (with v3 fallback) negotiates `(fourcc, modifier)` pairs dynamically; keep `allow_shm_fallback = true` for hybrid/PRIME-offload GPUs.
- `msaa_samples`: renderer MSAA sample count (e.g. `1`, `2`, `4`, `8`).
- `options_json`: JSON string of wallpaper-defined user properties.

## Reference: `[general]`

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

- `backend`:
  - `auto` (default): selects the native Windows backend on Windows, the native macOS backend on macOS, the GNOME extension backend on GNOME sessions, the native KDE Plasma 6 wallpaper plugin backend on KDE sessions when `io.github.weLayerd.plasma` is installed and selected, or `wlr-layer-shell` on other Wayland compositors.
  - `gnome` / `plasma` / `force_layer_shell`: explicit Linux overrides.
  - `[plasma].socket_path` (optional): custom Unix `SOCK_SEQPACKET` bridge socket path (defaults to `$XDG_RUNTIME_DIR/we-layerd-plasma.sock` or `WE_LAYERD_PLASMA_SOCKET`).
- `workshop_path`: optional custom directory containing Wallpaper Engine Workshop items (overrides automatic Steam library detection).
- `interactive`: forwards pointer movement, clicks, and scroll events to interactive wallpapers.
- `input_mode`: `"direct"` (default) or `"background_proxy"` (Niri backdrop input surface).
- `scale_mode`: `"cover"`, `"fit"`, or `"stretch"`.
- `multi_output_mode` (layer-shell):
  - `"independent"` (default): separate wallpaper or playlist per monitor.
  - `"clone"`: single shared renderer mirrored across all monitors.
  - `"span"`: single shared renderer cropped across monitors by layout geometry.
- `transition` / `transition_duration_ms` (layer-shell): `"none"` (default) or `"fade"` with duration in milliseconds.
- `force_scene_audio_loop`: loops one-shot scene sound effects for compatibility with wallpapers that expect looping audio.

## Reference: `[integrations]` and `[rules]`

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

- `media`: forwards MPRIS track metadata and playback status (Linux) to compatible scene/web wallpapers.
- `audio_spectrum`: opt-in 64-bin stereo desktop audio spectrum (PipeWire/PulseAudio monitor on Linux; CoreAudio Process Tap on macOS; WASAPI loopback on Windows).
- `focused` / `maximized` / `fullscreen`: per-output actions (`"keep"`, `"mute"`, `"pause"`). Rule pauses never override a user's manual pause.
- `[[rules.apps]]`: ordered per-application overrides (first match wins). Supports `app_id` (Wayland `app_id` / GNOME `wm_class`) and/or `title` with case-insensitive substring or `*` glob matching, `when` (`"any"`, `"focused"`, `"maximized"`, `"fullscreen"`), `action` (`"keep"`, `"mute"`, `"pause"`), and optional `all_outputs = true`.
- Runtime mute (`we-layerd ctl mute` / `unmute`) applies live without restarting workers and is remembered in `<config>.runtime-mute` next to `config.toml`.

## Reference: `[adaptive]`

```toml
[adaptive]
on_battery_fps = 24
on_battery = "keep"
low_battery_percent = 20
on_low_battery = "pause"
pause_on_lock = true
pause_on_idle_secs = 300
```

- `on_battery_fps`: caps renderer tick rate on battery without restarting sessions (combines with per-wallpaper `fps` and `max_fps`).
- `on_battery` / `on_low_battery`: `"keep"`, `"mute"`, or `"pause"`. `on_low_battery` defaults to `"pause"` when `low_battery_percent` is set.
- `pause_on_lock`: pauses rendering while the desktop session is locked.
- `pause_on_idle_secs`: pauses rendering after the given number of idle seconds.

## Reference: `[outputs]` and `[profiles]`

On Wayland, outputs are keyed by their stable `wl_output.name` (run `we-layerd outputs` to list them). Each output binds either a wallpaper (`wallpaper_id` + `source`) **or** a named `playlist`, never both.

```toml
[outputs."DP-1"]
wallpaper_id = "2222222222"
source = "/path/to/Steam/steamapps/workshop/content/431960/2222222222"

[outputs."HDMI-A-1"]
playlist = "Daily"
```

- **Single audio owner:** Only one active output owns audio playback at a time (first non-muted output in name order) so multiple displays never play duplicate soundtracks.
- **Named Profiles:** Saved multi-output layouts live under `[profiles.definitions.<Name>]` and can be applied via `we-gui`, `we-layerd profile apply <Name>`, or Smart Scenes.

## Reference: `[scenes]` (Smart Scenes)

Smart Scenes evaluate ordered `[[scenes.rules]]` across all supported backends (Linux Wayland/GNOME, macOS, and Windows) and apply the first matching saved Profile:

```toml
[scenes]
enabled = true
latitude = 35.6762
longitude = 139.6503

[[scenes.rules]]
profile = "Work"
start = "sunrise+30"   # HH:MM, "sunrise", "sunset", or with ±minutes offset
end = "sunset-15"
days = ["mon", "tue", "wed", "thu", "fri"]
power = "ac"           # "ac" or "battery"
appearance = "light"   # "light" or "dark"
outputs = ["DP-1"]
```

- **GUI Automation editor:** Open **Automation** in `we-gui` to create, reorder, duplicate, and offline-test rules. Saving runs `we-layerd reload-scenes`, updating only `[scenes]` and `[adaptive]` without resetting active wallpapers or playlists.
- Manual wallpaper/profile switches take precedence until the next scene transition or manual override reset.

## Reference: `[playlists]`

```toml
[playlists]
active = "Daily"

[playlists.definitions.Daily]
mode = "repeat"              # "sequential", "repeat", "shuffle", or "manual"
default_duration_ms = 1800000

[[playlists.definitions.Daily.items]]
wallpaper_id = "1234567890"
source = "/path/to/Steam/steamapps/workshop/content/431960/1234567890"

[[playlists.definitions.Daily.items]]
wallpaper_id = "9876543210"
source = "/path/to/Steam/steamapps/workshop/content/431960/9876543210"
duration_ms = 300000
```

Playlists are daemon-owned (they keep advancing after closing `we-gui`), and per-output playback cursors persist across daemon restarts.

## Reference: `[hooks]`

Hooks run asynchronously without blocking rendering:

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

### Environment Variables Provided to Hooks

| Variable | Available In | Description |
| --- | --- | --- |
| `WE_LAYERD_EVENT` | Both | `"wallpaper_applied"` or `"profile_switched"` |
| `WE_LAYERD_OUTPUT` | `wallpaper_applied` | Output name (e.g. `DP-1`) |
| `WE_LAYERD_SOURCE` | `wallpaper_applied` | Wallpaper directory path |
| `WE_LAYERD_WALLPAPER_ID` | `wallpaper_applied` | Workshop item ID (when available) |
| `WE_LAYERD_TITLE` | `wallpaper_applied` | Wallpaper title from `project.json` |
| `WE_LAYERD_TYPE` | `wallpaper_applied` | `scene`, `video`, or `web` |
| `WE_LAYERD_PREVIEW` | `wallpaper_applied` | Preview image file path (when available) |
| `WE_LAYERD_BACKEND` | `wallpaper_applied` | Active backend name |
| `WE_LAYERD_GENERATION` | `wallpaper_applied` | Monotonic apply generation counter |
| `WE_LAYERD_BG_COLOR` | `wallpaper_applied` (`extract_palette = true`) | Dominant background color (`#rrggbb`) |
| `WE_LAYERD_ACCENT_COLOR` | `wallpaper_applied` (`extract_palette = true`) | Dominant accent color (`#rrggbb`) |
| `WE_LAYERD_PALETTE` | `wallpaper_applied` (`extract_palette = true`) | Comma-separated palette colors (`#rrggbb,...`) |
| `WE_LAYERD_PROFILE` | `profile_switched` | Applied profile name |
| `WE_LAYERD_TRIGGER` | `profile_switched` | `"manual"` or `"scene"` |
