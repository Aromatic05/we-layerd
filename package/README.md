# Native Packages

This directory contains reproducible local package builds for supported Linux distributions and macOS.

```text
package/
├── appimage/  portable Linux x86_64 AppImage build
├── archlinux/ Arch Linux PKGBUILD (makepkg -si)
├── common/    shared source-vendoring, dependency pins, and patches
├── fedora/    Fedora 44/45 RPM/SRPM build
├── macos/     macOS Apple Silicon self-contained .app / .dmg bundle
├── nix/       Nix package and development shell definitions
└── ubuntu/    Ubuntu 24.04 / 26.04 LTS DEB build
```

Run the build entry points from the repository root:

```bash
# Arch Linux (from package/archlinux)
(cd package/archlinux && makepkg -si)

# Linux packages
package/appimage/build.sh
package/fedora/build.sh
package/ubuntu/build.sh

# macOS (.app + .dmg)
package/macos/build.sh --release --dmg
```

For Nix/NixOS, use the repository flake:

```bash
nix build
nix develop
```

The flake also exports `nixosModules.default`, with `services.we-layerd.enable` providing the package and systemd user service.

The distro-specific build scripts resolve the repository root themselves, verify external downloads against `package/common/versions.env`, and place temporary build state under their own `out/` directory. See [`docs/BUILDING.md`](../docs/BUILDING.md) or [`docs/BUILDING.zh-CN.md`](../docs/BUILDING.zh-CN.md) for full dependency lists and step-by-step instructions.

The `we-layerd` project code is licensed under `GPL-2.0-or-later`. The bundled `wallpaper-engine-renderer` retains its own GPL v2 license, and other third-party components retain their respective upstream licenses.
