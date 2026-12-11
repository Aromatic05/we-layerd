# GNOME Shell Extension (`we-layerd@aromatic`)

Supports **GNOME Shell 45 – 51**.

## Installation

- **Native packages (Arch `PKGBUILD`, Fedora RPM, Ubuntu DEB)** install the extension automatically into `/usr/share/gnome-shell/extensions/we-layerd@aromatic/`.
- **Source installs (`cargo xtask install`)** install it into `~/.local/share/gnome-shell/extensions/we-layerd@aromatic/` (or `/usr/share/...` with `--prefix /usr`).
- **AppImage** users can install it for the current user with:
  ```bash
  ./we-layerd-*.AppImage --install-gnome-extension
  ```
- **Manual install:** copy `contrib/gnome-shell-extension/we-layerd@aromatic` into `~/.local/share/gnome-shell/extensions/`.

After installing, log out and back in, then enable **we-layerd** in GNOME Extensions (or run `gnome-extensions enable we-layerd@aromatic`).

## What It Does

The extension exposes the D-Bus service `io.github.weLayerd.Gnome` to:

- Pin each per-monitor `we-layerd` renderer window to the desktop background layer (and survive "Show Desktop").
- Report window states (`GetWindowStatesV2`, with `GetWindowStates` fallback) so `we-layerd` can apply fullscreen, maximized, focused, and per-app pause/mute rules on GNOME.
