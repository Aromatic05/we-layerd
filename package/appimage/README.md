# AppImage package

Build the x86_64 AppImage from the repository root:

```bash
package/appimage/build.sh
```

The result is written to `package/appimage/out/we-layerd-<version>-x86_64.AppImage`.
The AppImage starts `we-gui` by default. The daemon CLI remains available through:

```bash
./we-layerd-*.AppImage --cli --help
```

For GNOME, explicitly install the bundled extension into the current user's data directory:

```bash
./we-layerd-*.AppImage --install-gnome-extension
```

For KDE Plasma 6, install the bundled public-ABI wallpaper plugin into the current user's data directory:

```bash
./we-layerd-*.AppImage --install-plasma-plugin
```

The build bundles CEF, DXC, GTK-related libraries, GStreamer and its installed plugins. It deliberately does not bundle glibc, the ELF dynamic loader, or the host OpenGL/Vulkan/VA-API driver stack. `build.sh` audits both the AppDir and the final extracted AppImage and fails if a glibc component is present.

Build on the oldest supported distribution baseline. Ubuntu 22.04 (glibc 2.35) is the currently tested AppImage baseline (using DXC 1.8.2505.1 and GStreamer 1.20 CPU fallback so the bundle runs on Ubuntu 22.04+ while the Ubuntu 24.04/26.04 `.deb` builds keep the GStreamer 1.24 VA-API/DMA-BUF path); building on a newer glibc raises the minimum host requirement even though glibc itself is not bundled.
