# CLI, Daemon & Autostart

This guide covers command-line control of `we-layerd`, IPC behavior, and login autostart on Linux, macOS, and Windows.

## Table of Contents

- [IPC and Single-Instance Locking](#ipc-and-single-instance-locking)
- [Start on Login (Linux & macOS)](#start-on-login-linux--macos)
- [CLI Command Reference](#cli-command-reference)
  - [Running & Reconfiguring](#running--reconfiguring)
  - [Playback & Runtime Controls (`ctl`)](#playback--runtime-controls-ctl)
  - [Playlists & Profiles](#playlists--profiles)
  - [Diagnostics & Inspection](#diagnostics--inspection)

## IPC and Single-Instance Locking

- **Linux:** Control IPC uses an abstract Unix socket (`we-layerd.control.<uid>`) with `SO_PEERCRED` UID verification and a private file-socket fallback under `$XDG_RUNTIME_DIR/we-layerd/control.sock` (or `~/.config/we-layerd/control.sock`, `0700`/`0600`).
- **macOS:** Control IPC uses a private (`0700`/`0600`) Unix domain socket under `~/.config/we-layerd/control.sock` with `getpeereid` UID verification.
- **Windows:** Control IPC uses a local-only Named Pipe (`PIPE_REJECT_REMOTE_CLIENTS`) restricted to the current user SID.
- Daemon startup acquires an instance lock; launching a second daemon under the same user returns an `already running` error.

## Start on Login (Linux & macOS)

### Linux (`systemd --user`)

Native packages install `we-layerd.service` as a systemd user unit. Enable it for future graphical logins:

```bash
systemctl --user enable --now we-layerd.service
```

The service loads `~/.config/we-layerd/config.toml` so your last saved wallpaper, playlists, and output bindings restore automatically. You can toggle the same setting in `we-gui` under **Settings → Behaviour → Start wallpaper on login** (AppImage and local builds create a unit under `~/.config/systemd/user/`).

Closing `we-gui` does not stop a daemon managed by systemd or another external process.

### macOS (`LaunchAgents`)

Toggle **Settings → Behaviour → Start wallpaper on login** in `we-gui` to manage the native menu bar LaunchAgent under `~/Library/LaunchAgents/`:

- `io.github.aromatic05.we-gui.plist` (launches `WE Layerd` in the menu bar with `--tray` and restores your saved wallpaper configuration)

On macOS, closing the main window keeps wallpapers running from the menu bar, while quitting from the menu bar icon (or `⌘Q`) stops `we-layerd` cleanly so no unreachable tray-less background process remains.

## CLI Command Reference

### Running & Reconfiguring

`run`, `doctor`, and `print-config` automatically load the default config file (`~/.config/we-layerd/config.toml` on Linux/macOS, or `%APPDATA%\we-layerd\config.toml` on Windows) when `--config` is omitted. Add `-v`/`--verbose` or `--log-level <trace|debug|info|warn|error>` before any subcommand to adjust logging verbosity.

```bash
# Start the daemon in the foreground (uses default config when --config is omitted)
we-layerd run
we-layerd -v run --config ~/.config/we-layerd/config.toml

# Reconfigure a running daemon with an updated config
we-layerd switch --config ~/.config/we-layerd/config.toml

# Hot-reload only [scenes] and [adaptive] without resetting live playback or playlists
we-layerd reload-scenes --config ~/.config/we-layerd/config.toml
```

### Playback & Runtime Controls (`ctl`)

```bash
we-layerd ctl status         # Print live daemon, output, integration, and scene status (add --json for JSON)
we-layerd ctl pause          # Pause playback (manual pause persists across rule changes)
we-layerd ctl resume         # Resume playback
we-layerd ctl mute           # Mute all outputs live (persisted in <config>.runtime-mute)
we-layerd ctl unmute         # Restore audio live
we-layerd ctl reload         # Reload the active configuration
we-layerd ctl stop           # Stop the running daemon
```

### Playlists & Profiles

Control daemon-managed playlists globally or per output (`--output <name>`):

```bash
we-layerd playlist play "Daily"
we-layerd playlist next
we-layerd playlist previous
we-layerd playlist stop

# Target a specific output on multi-monitor setups
we-layerd playlist play "Daily" --output DP-1
we-layerd playlist next --output DP-1
we-layerd playlist previous --output DP-1
we-layerd playlist stop --output DP-1
```

`playlist stop` halts automatic progression while keeping the current wallpaper running. Playlist cursors are restored automatically after daemon restarts.

Apply a saved multi-output profile:

```bash
we-layerd profile apply "Work"
```

### Diagnostics & Inspection

```bash
# Run environment, compositor, IPC, hook, scene, renderer, and config diagnostics (exits non-zero on ERR)
we-layerd doctor
we-layerd doctor --json

# Print the resolved effective configuration as TOML or JSON
we-layerd print-config
we-layerd print-config --json

# List discovered display names as JSON (add --geometry for rotated on-screen sizes)
we-layerd outputs
we-layerd outputs --geometry
```

See [CONFIGURATION.md](./CONFIGURATION.md) for the full `config.toml` schema.
