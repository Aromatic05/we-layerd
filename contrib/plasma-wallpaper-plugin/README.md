# we-layerd KDE Plasma 6 Wallpaper Plugin

Native KDE Plasma 6 wallpaper plugin for `we-layerd`.

## Why this plugin exists

On KDE Plasma (KWin), `plasmashell` draws its static wallpaper, desktop icons (`FolderView`), and desktop widgets inside one desktop window, and KWin stacks `wlr-layer-shell` `Layer::Background` surfaces on top of it. Using a native `Plasma/Wallpaper` plugin renders the wallpaper **behind** Plasma's desktop icons and context menus while still passively forwarding pointer events to interactive wallpapers.

## Zero Qt Private ABI

`libwe_plasma_plugin.so` intentionally links **only** public Qt 6 libraries (`Qt6::Core`, `Qt6::Gui`, `Qt6::Quick`, `Qt6::Qml`) and resolves EGL/GL DMA-BUF extensions dynamically at runtime:

- No `Qt6::GuiPrivate` / `Qt6::QuickPrivate` / `QRhi` (`Qt_6_PRIVATE_API`)
- No `libPlasma` or `KF6` C++ linkage
- All heavy rendering (Vulkan Scene, GStreamer Video, CEF Web) remains isolated inside the `we-layerd` daemon process and streams DMA-BUF / SHM frames over an `AF_UNIX` `SOCK_SEQPACKET` socket (`$XDG_RUNTIME_DIR/we-layerd-plasma.sock`).

## Build, Test, and User-Local Install

```bash
./contrib/plasma-wallpaper-plugin/install.sh
```

Then in KDE Plasma:
1. Right-click the desktop → **Configure Desktop and Wallpaper** → select **we-layerd** as the Wallpaper Type.
2. In `~/.config/we-layerd/config.toml`, set:
   ```toml
   [general]
   backend = "plasma"
   ```
   (Or leave `backend = "auto"`, which automatically uses `plasma` on KDE once the plugin is installed and configured.)
