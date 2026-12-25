# Troubleshooting

Start with the built-in diagnostics before digging into logs manually.

## Table of Contents

- [Step 1: Run Built-in Diagnostics](#step-1-run-built-in-diagnostics)
- [No Wallpaper Shown or Black Screen](#no-wallpaper-shown-or-black-screen)
- [Renderer Library Cannot Be Loaded](#renderer-library-cannot-be-loaded)
- [Web Wallpapers Fail or Show Black Screen (Linux CEF)](#web-wallpapers-fail-or-show-black-screen-linux-cef)
- [Audio or Audio Spectrum Does Not Work](#audio-or-audio-spectrum-does-not-work)
- [Built-in Steam Workshop Browser Cannot Connect or Download](#built-in-steam-workshop-browser-cannot-connect-or-download)
- [GNOME Desktop Issues](#gnome-desktop-issues)
- [DMA-BUF & Hybrid / PRIME GPU Issues](#dma-buf--hybrid--prime-gpu-issues)
- [`we-layerd ctl` Cannot Connect](#we-layerd-ctl-cannot-connect)

## Step 1: Run Built-in Diagnostics

1. **In `we-gui`:** Open **Settings** (`⚙ Settings`) and scroll to **Environment diagnostics** / **Renderer diagnostics** to view live daemon status, active backend, per-output errors, and `we-layerd doctor` output in one place.
2. **In a terminal:**
   ```bash
   we-layerd doctor                 # defaults to ~/.config/we-layerd/config.toml (add --json for machine-readable output)
   we-layerd ctl status             # add --json for JSON output
   ```
   `we-layerd doctor` exits non-zero whenever any `ERR` check fails. Pay attention to `phase`, `last_error`, `renderer_version`, `output_count`, and `[integration_runtime]`.

## No Wallpaper Shown or Black Screen

- Confirm `renderer.source` points to a real Workshop item directory (containing `project.json`), not a standalone video file.
- Confirm `renderer.assets_path` points to Wallpaper Engine's `assets/` directory.
- On Linux Wayland, confirm your compositor exposes `zwlr_layer_shell_v1` (or that you are using the GNOME extension on GNOME).
- If `we-layerd doctor` reports `ERR global wl_compositor` or `ERR global zwlr_layer_shell_v1`, your current session does not expose layer-shell.
- If `we-layerd doctor` reports `WARN global wp_viewporter` or `WARN global wp_fractional_scale_manager_v1`, wallpapers still run, but fractional HiDPI scaling is limited.

## Renderer Library Cannot Be Loaded

`we-layerd` searches for the renderer library in this order:

1. `renderer.library_path` in `config.toml`
2. Bundled `Frameworks/libwallpaper-engine-renderer.dylib` (macOS `.app` bundle) or `wallpaper-engine-renderer.dll` alongside `we-layerd.exe` (Windows)
3. `~/.local/lib/libwallpaper-engine-renderer.so`
4. `/usr/lib/libwallpaper-engine-renderer.so` and standard system library paths

For source builds, make sure the submodule was initialized and built:

```bash
cd we-layerd
git submodule update --init --recursive
cargo build --locked --workspace --release
```

## Web Wallpapers Fail or Show Black Screen (Linux CEF)

- The Linux CEF helper (`we-cef-helper`) currently supports **Linux `x86_64`** only.
- On AMD GPUs with CEF 156+, `we-layerd` automatically applies `AMD_DEBUG=nodcc` for CEF GPU subprocesses.
- When the compositor/GPU lacks compatible DRM modifiers or accelerated frames time out, the renderer automatically restarts CEF in CPU `OnPaint` / SHM fallback mode. Ensure `renderer.allow_shm_fallback = true`.

## Audio or Audio Spectrum Does Not Work

- **Multi-monitor audio:** By design, only one output owns audio playback at a time (the first non-muted output by name) so displays never play overlapping soundtracks.
- **Runtime mute:** Check `[integration_runtime].manual_muted` in `we-layerd ctl status`. If muted, run `we-layerd ctl unmute` or remove `<config>.runtime-mute`.
- **Linux audio spectrum:** Requires `integrations.audio_spectrum = true` and an active PipeWire/PulseAudio monitor (`@DEFAULT_MONITOR@`).
- **macOS audio spectrum:** Uses CoreAudio Process Tap. On first enable, grant **System Audio Recording** permission when macOS prompts (or in **System Settings → Privacy & Security → Screen & System Audio Recording**), then restart the app.
- **Windows audio spectrum:** Uses WASAPI loopback on the default playback device.

## Built-in Steam Workshop Browser Cannot Connect or Download

- `we-workshop-helper` supports **Linux**, **macOS**, and **Windows**:
  - **Standalone mode (Windows, macOS, and Linux without Steam running):** Sign in via Steam QR code or credentials inside `we-gui`. Your password is never stored; the session refresh token is stored in your OS keychain (when available), and Steam Guard machine data is cached in the user cache directory. Downloading Workshop items or shared Scene `assets/` requires a Steam account that owns Wallpaper Engine (`431960`).
  - **Local Steam client mode (Linux):** Automatically used when Steam is running locally. If `we-workshop-helper` cannot locate `libsteam_api.so`, verify Steam is installed or set `WE_STEAM_API_PATH=/path/to/libsteam_api.so`.
- If sign-in expires or Steam Guard times out, click **Sign Out** (or reopen the sign-in dialog) and sign in again.

## GNOME Desktop Issues

- Verify the bundled `we-layerd@aromatic` extension is installed under `~/.local/share/gnome-shell/extensions/` or `/usr/share/gnome-shell/extensions/` and enabled in GNOME Extensions (supports GNOME Shell 45–51).
- AppImage users can install it with `./we-layerd-*.AppImage --install-gnome-extension`.
- After enabling the extension for the first time, log out and back in.
- Keep `general.backend = "auto"` (or `"gnome"`).

## KDE Plasma 6 Desktop Issues

- On KDE Plasma (KWin), `wlr-layer-shell` places its background surface above Plasma's desktop icons (`FolderView`). Use the bundled native KDE Plasma 6 wallpaper plugin (`io.github.weLayerd.plasma`) instead so desktop icons, right-click menus, drag selection, and interactive wallpapers all work together.
- Verify the plugin is installed under `/usr/share/plasma/wallpapers/io.github.weLayerd.plasma/` or `~/.local/share/plasma/wallpapers/io.github.weLayerd.plasma/` (AppImage users can install it with `./we-layerd-*.AppImage --install-plasma-plugin`, or run `contrib/plasma-wallpaper-plugin/install.sh` from source).
- Right-click the desktop → **Configure Desktop and Wallpaper** → select **we-layerd** as the wallpaper type, and keep `general.backend = "auto"` (or set `general.backend = "plasma"`).
- Run `we-layerd doctor` to verify `plasma_plugin`, `plasma_wallpaper_selected`, and `plasma_socket`.

## DMA-BUF & Hybrid / PRIME GPU Issues

- Keep `renderer.prefer_dmabuf = true` and `renderer.allow_shm_fallback = true`.
- Check `dmabuf_formats_known` and `dmabuf_format_count` in `we-layerd ctl status`.
- On hybrid/PRIME-offload laptops, SHM fallback is required and used automatically.

## `we-layerd ctl` Cannot Connect

Verify:
- The daemon is running (`pgrep -a we-layerd` or `systemctl --user status we-layerd.service`).
- `XDG_RUNTIME_DIR` matches your active graphical session (Linux).
- You are running `we-layerd ctl` as the same user as the daemon.
