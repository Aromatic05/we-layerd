# Architecture

## Table of Contents

- [Workspace Layout](#workspace-layout)
- [Multi-Backend Runtime](#multi-backend-runtime)
  - [Wayland Layer-Shell (`src/backend/layer_shell/`)](#wayland-layer-shell-srcbackendlayer_shell)
  - [GNOME Backend (`src/backend/gnome/`)](#gnome-backend-srcbackendgnome)
  - [macOS Backend (`src/backend/macos/`)](#macos-backend-srcbackendmacos)
- [Shared Runtime Subsystems (`src/runtime/` & `src/hooks.rs`)](#shared-runtime-subsystems-srcruntime--srchooksrs)
- [Renderer Source of Truth](#renderer-source-of-truth)

## Workspace Layout

- `we-layerd` (root crate)
  - Daemon entrypoint (`src/main.rs`, `src/app.rs`, `src/cli.rs`)
  - Configuration loader (`src/config.rs`) and IPC control server (`src/ipc.rs`)
  - Platform presentation backends (`src/backend/{layer_shell,gnome,macos,wayland_common}`)
  - Runtime policy, automation, playlist, media, audio, and hook subsystems (`src/runtime/`, `src/hooks.rs`)
  - Build integration for the `wallpaper-engine-renderer` C++ submodule
- `crates/we-core`
  - Shared TOML config model, Steam/Workshop path discovery, wallpaper metadata scanning, and palette helpers
- `crates/we-renderer-sys`
  - Raw C ABI bindings for `wallpaper/abi/WeRenderer.h` and dynamic symbol loading
- `crates/we-renderer`
  - Safe Rust wrapper for renderer sessions, frame ownership / fd duplication, and input event encoding
- `crates/we-workshop`
  - Pure-Rust standalone Steam CM/Depot/UGC backend plus optional Linux Steamworks (`libsteam_api.so`) integration, exposed via the `we-workshop-helper` binary for in-GUI Workshop browsing, auth, downloads, and on-demand Scene `assets/` sync
- `apps/we-gui`
  - Iced desktop GUI (Adwaita styling): wallpaper library, Steam Workshop browser, playlists, multi-output profiles, Smart Scenes automation editor, Settings & built-in Diagnostics, tray controls, and login autostart (`systemd --user` / macOS menu bar `LaunchAgent`)
- `xtask`
  - Source-build install/uninstall automation (`cargo xtask install` / `uninstall`)

## Multi-Backend Runtime

`we-layerd` runs wallpapers natively without Wine or X11 window capture. Backend selection defaults to `auto` and dispatches to one of three native backends:

### Wayland Layer-Shell (`src/backend/layer_shell/`)

```text
Wayland output discovery (wl_output.name v4)
-> layer-shell orchestrator
-> isolated output worker(s) (independent, clone, or span mode)
-> renderer dynamic library + renderer session
-> frame-callback paced present with bounded in-flight buffers
-> DMA-BUF (linux-dmabuf v4 surface feedback / v3 fallback) or SHM present
-> optional fade transition & pointer input forwarding (direct or background_proxy)
-> live per-output status, playlist cursor, and single audio owner
```

- Output hotplug reconciliation starts or stops only affected workers without tearing down healthy displays.
- Exact `(fourcc, modifier)` pairs are negotiated dynamically against `wallpaper-engine-renderer`, with automatic SHM fallback on hybrid/PRIME setups.

### GNOME Backend (`src/backend/gnome/`)

- Uses the bundled `we-layerd@aromatic` GNOME Shell extension (GNOME Shell 45–51) over D-Bus (`io.github.weLayerd.Gnome`).
- Runs one native renderer window per monitor, maintains a single audio owner across displays, paces occluded windows, and drives window pause/mute rules through the extension's `GetWindowStatesV2` bridge.

### KDE Plasma 6 Backend (`src/backend/plasma/`)

- Pairs with the bundled `io.github.weLayerd.plasma` `Plasma/Wallpaper` KPackage (`contrib/plasma-wallpaper-plugin/`) over a local `AF_UNIX` `SOCK_SEQPACKET` bridge (`$XDG_RUNTIME_DIR/we-layerd-plasma.sock`) with `SCM_RIGHTS` file-descriptor passing.
- The Qt6 QML plugin links strictly public Qt 6 libraries (`Qt6::Core/Gui/Quick/Qml`, zero `Qt_6_PRIVATE_API` / `libPlasma` / `KF6`), imports DMA-BUF frames via EGL + `QNativeInterface::QSGOpenGLTexture` (with SHM fallback), and passively observes window pointer events so Plasma desktop icons, right-click menus, and drag selection stay intact.

### macOS Backend (`src/backend/macos/`)

- Targets Apple Silicon (`macOS 13.0+`) via Objective-C++ / Cocoa bridges (`bridge.mm`, `audio_macos.mm`).
- Renders Scene wallpapers through Vulkan / MoltenVK on Metal (with CoreText text layout and AVFoundation video textures), Video wallpapers via native `AVFoundation`, and Web wallpapers via native `WKWebView`.
- Captures desktop audio spectrum via **CoreAudio Process Tap** and honors per-display wallpapers, playlists, and user properties.

## Shared Runtime Subsystems (`src/runtime/` & `src/hooks.rs`)

- `playlist.rs` — daemon-owned named playlists (`sequential`, `repeat`, `shuffle`, `manual`) with persistent per-output cursors.
- `rules.rs` — per-output window rules (`focused`, `maximized`, `fullscreen`) and ordered per-app overrides (`[[rules.apps]]`), kept strictly separate from manual pause.
- `scenes.rs` — ordered Smart Scene evaluation (clock time, solar sunrise/sunset, weekdays, power state, system light/dark appearance, connected outputs).
- `power.rs`, `session.rs`, `appearance.rs` — battery level/charging state, screen lock/idle pause, and light/dark appearance observers.
- `media.rs`, `audio.rs` — MPRIS metadata collector (Linux) and 64-bin stereo audio spectrum capture (PipeWire/PulseAudio on Linux; CoreAudio Process Tap on macOS).
- `status.rs` — structured live runtime snapshot served via `we-layerd ctl status` and displayed in `we-gui`'s Settings diagnostics section.
- `hooks.rs` — asynchronous `wallpaper_applied` and `profile_switched` command hooks with optional preview color palette extraction.

## Renderer Source of Truth

Wayland layer-shell presentation is aligned with:

```text
third_party/wallpaper-engine-renderer/standalone_layer_view/layerwallpaper.cpp
```
