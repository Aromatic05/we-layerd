# Native packages

The packaging tree contains reproducible local package builds for the supported distribution baselines.

```text
package/
├── appimage/ portable x86_64 AppImage build
├── common/   shared source-vendoring, dependency pins, and patches
├── fedora/   Fedora 44/45 RPM/SRPM build
├── nix/      Nix package and development shell definitions
└── ubuntu/   Ubuntu 26.04 DEB build
```

Run the build entry points from any directory:

```bash
package/appimage/build.sh
package/fedora/build.sh
package/ubuntu/build.sh
```

For Nix/NixOS, use the repository flake:

```bash
nix build
nix develop
```

The flake also exports `nixosModules.default`, with `services.we-layerd.enable` providing the package and systemd user service.

The distro-specific build scripts resolve the repository root themselves, verify external downloads, and place all temporary build state under their own `out/` directory. See [`docs/BUILDING.md`](../docs/BUILDING.md) or [`docs/BUILDING.zh-CN.md`](../docs/BUILDING.zh-CN.md) for dependency installation and distrobox validation.

The we-layerd project code is licensed under `GPL-2.0-or-later`. The bundled
wallpaper-engine-renderer retains its own GPL v2 license, and other third-party
components retain their respective upstream licenses. Distribution packages
include the applicable project and renderer license texts alongside their
existing third-party notices.