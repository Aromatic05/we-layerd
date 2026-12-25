# we-layerd

[简体中文](./docs/README.zh-CN.md)

A native Wallpaper Engine runtime and desktop GUI for **Linux (Wayland & GNOME)**, **macOS (Apple Silicon)**, and **Windows (x64 & ARM64)**. `we-layerd` runs **Scene**, **Video**, and **Web** wallpapers natively without Wine, while `we-gui` lets you browse Steam Workshop, customize wallpaper properties, and manage multi-monitor setups.

## Screenshots

### Wallpaper library

![we-gui wallpaper library](./screenshot/we-gui-library.png)

<table>
  <tr>
    <td><img src="./screenshot/scene-wallpaper.png" alt="A scene wallpaper running on Wayland"></td>
    <td><img src="./screenshot/web-wallpaper.png" alt="A web wallpaper running on Wayland"></td>
  </tr>
  <tr>
    <td align="center">Scene wallpaper</td>
    <td align="center">Web wallpaper</td>
  </tr>
</table>

## Supported Platforms & Installation

| Platform | Desktop / Backend | Recommended Installation |
| --- | --- | --- |
| **Arch Linux** | Wayland (`wlr-layer-shell`) / GNOME | Build & install with in-repo [`PKGBUILD`](./docs/BUILDING.md#arch-linux-recommended-pkgbuild) (`makepkg -si`) |
| **Fedora 44 / 45** | Wayland / GNOME | Download `.rpm` from [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) or [build locally](./docs/BUILDING.md#fedora-44-and-fedora-45) |
| **Ubuntu 24.04 / 26.04 LTS** | Wayland / GNOME | Download `.deb` from [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) or [build locally](./docs/BUILDING.md#ubuntu-2404-and-2604-lts) |
| **Nix / NixOS** | Wayland / GNOME | Repository flake (`nix build` / `nixosModules.default`) — see [NixOS guide](./docs/BUILDING.md#nix--nixos) |
| **Other Linux (x86_64)** | Wayland / GNOME / KDE Plasma 6 | Portable [AppImage](https://github.com/Aromatic05/we-layerd/releases) (`--install-gnome-extension` for GNOME, `--install-plasma-plugin` for KDE Plasma 6) |
| **macOS (Apple Silicon, 13.0+)** | Native macOS (Metal/MoltenVK, AVFoundation, WKWebView) | Download `.dmg` from [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) or [build locally](./docs/BUILDING.md#macos-apple-silicon) |
| **Windows 10 / 11 (x64 & ARM64)** | Native Windows (Vulkan, Media Foundation, WebView2, Win11 24H2 DirectComposition) | Download portable `.zip` from [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) |

> **GNOME users:** Enable the bundled `we-layerd@aromatic` GNOME Shell extension (supports GNOME 45–51) and log out/in after installation.
>
> **KDE Plasma 6 users:** Select the bundled **we-layerd** (`io.github.weLayerd.plasma`) wallpaper plugin in **Configure Desktop and Wallpaper** so desktop icons, right-click menus, and interactive wallpapers all work together (AppImage users: run `./we-layerd-*.AppImage --install-plasma-plugin` first).

## Quick Start

1. **Install `we-layerd`** using one of the packages above (or follow [Building and Installation](./docs/BUILDING.md)).
2. **Launch the GUI:**
   ```bash
   we-gui
   ```
   On macOS, open **WE Layerd.app**. On Windows, extract the release `.zip` and launch **we-gui.exe**.
3. **Pick and apply a wallpaper:**
   - `we-gui` automatically detects local Steam / Wallpaper Engine Workshop libraries.
   - Or open the built-in **Workshop** tab on Linux, macOS, or Windows to search, subscribe, and download wallpapers directly (via your local Steam client on Linux, or built-in standalone Steam QR/credentials sign-in without running Steam).
   - Click any wallpaper to customize its properties and apply it immediately—no manual daemon restart required.

> Most users never need to edit config files by hand; `we-gui` manages `~/.config/we-layerd/config.toml` automatically.

## Key Features

### Wallpaper Engine Compatibility & Workshop
- **Native Scene, Video, and Web wallpapers** — no Wine or X11 window capture.
- **Built-in Steam Workshop browser** — browse, search, subscribe, vote, and download Workshop items and shared Scene `assets/` directly inside `we-gui` on Linux, macOS, and Windows (supports both local Steam client mode on Linux and standalone Steam QR/credentials sign-in).
- **Per-wallpaper customization** — exposes wallpaper-defined toggles, sliders, choices, colors, text, files, and directories with visible-property search, and remembers settings per wallpaper.
- **Large library friendly** — fast title search, type filters, and animated GIF previews.
- See the [Compatibility Matrix](./docs/COMPATIBILITY.md) for detailed Wallpaper Engine feature, compositor, GPU, and macOS coverage.

### Multi-Monitor, Playback & Transitions
- **Per-output wallpapers & playlists** — assign different wallpapers or daemon-managed playlists (`sequential`, `repeat`, `shuffle`, `manual`) to each monitor, with cursor persistence across restarts.
- **Multi-monitor presentation modes** — choose **Independent**, **Clone** (mirrored), or **Span** (stretched across displays) on layer-shell compositors.
- **Smooth transitions** — optional fade transition when switching wallpapers.
- **Full playback control** — per-wallpaper FPS, global FPS cap, playback speed, volume, mute, scaling (`cover` / `fit` / `stretch`), rotation (`0°`–`270°`), and interactive mouse input.

### Smart Automation, Rules & Integrations
- **Window & per-app rules** — automatically pause or mute per display when windows are focused, maximized, or fullscreen, with per-application overrides (`[[rules.apps]]`) to exempt terminals or force-pause heavy apps.
- **Adaptive power & session pause** — cap FPS or pause/mute on battery or low battery, and pause automatically when the screen locks or goes idle.
- **Smart Scenes** — switch saved multi-monitor **Profiles** automatically by clock time, **sunrise/sunset** (solar coordinates), weekday, power source, **light/dark system appearance**, or connected monitors, with an offline scenario tester in `we-gui`.
- **Media & audio spectrum** — forwards MPRIS track metadata (Linux) and optional 64-bin stereo desktop audio spectrum (PipeWire/PulseAudio on Linux, CoreAudio Process Tap on macOS, WASAPI loopback on Windows) to compatible wallpapers.
- **Wallpaper & profile hooks** — run custom commands on wallpaper or profile switches, with built-in dominant color palette extraction (`WE_LAYERD_BG_COLOR`, `WE_LAYERD_ACCENT_COLOR`, `WE_LAYERD_PALETTE`) for desktop theme sync.

### Desktop Experience & Diagnostics
- **System tray & autostart** — keeps wallpapers running in the background after closing the GUI window, with one-click login autostart (`systemd --user` on Linux; menu bar `LaunchAgent` on macOS where quitting the menu bar app also stops wallpapers cleanly).
- **Built-in Diagnostics** — inspect live daemon status, backend/renderer capabilities, and `we-layerd doctor` output directly under **Settings** in `we-gui`.
- **Bilingual UI** — instant switching between English and Simplified Chinese, following system light/dark appearance.

## Requirements

- **Linux:** Wayland session with a `wlr-layer-shell` compositor (niri, Hyprland, KDE Plasma, Sway, etc.) or GNOME 45–51 with the bundled extension; x86_64 for the CEF web wallpaper helper.
- **macOS:** Apple Silicon running macOS 13.0 or later. (Enabling desktop audio spectrum prompts for system audio capture permission.)
- **Windows:** Windows 10 or Windows 11 (x64 or ARM64) with a Vulkan-capable GPU and Microsoft Edge WebView2 Runtime (preinstalled on Windows 11) for Web wallpapers.
- **Wallpapers:** A Steam account owning Wallpaper Engine (to download Workshop wallpapers and shared Scene `assets/` on demand inside `we-gui`), or an existing local Wallpaper Engine / Workshop directory.

## Documentation

- [Building and Installation](./docs/BUILDING.md) — Arch `PKGBUILD`, Fedora RPM, Ubuntu DEB, NixOS, AppImage, macOS `.app`/`.dmg`, and source builds
- [Compatibility Matrix](./docs/COMPATIBILITY.md) — Wallpaper Engine features, Wayland compositors, GPUs, and macOS support
- [Configuration Guide](./docs/CONFIGURATION.md) — ready-to-use recipes and full `config.toml` reference
- [CLI, Daemon & Autostart](./docs/ADVANCED.md) — IPC commands, playlists, profiles, systemd, and macOS LaunchAgents
- [Troubleshooting](./docs/TROUBLESHOOTING.md) — symptom-based fixes and built-in diagnostics
- [Architecture](./docs/ARCHITECTURE.md) — workspace crates, backends, and runtime overview
- [中文文档](./docs/README.zh-CN.md)

## License

The `we-layerd` project code is licensed under the GNU General Public License, version 2 or (at your option) any later version (`GPL-2.0-or-later`). See [LICENSE](./LICENSE).

The [wallpaper-engine-renderer](./third_party/wallpaper-engine-renderer/LICENSE) submodule and other third-party components retain their respective upstream licenses.
