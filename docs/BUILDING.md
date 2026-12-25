# Building and Installation

This guide covers prebuilt package installation, distribution-native packaging, and source builds for Linux and macOS.

> **Looking for prebuilt packages?** Check [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) for Fedora RPMs, Ubuntu DEBs, and x86_64 AppImages before building from source.

## Table of Contents

- [Getting the Source](#getting-the-source)
- [Arch Linux (Recommended: PKGBUILD)](#arch-linux-recommended-pkgbuild)
  - [Build & Install with `makepkg` (Recommended)](#build--install-with-makepkg-recommended)
  - [Manual Source Build (Developers)](#manual-source-build-developers)
- [Fedora 44 and Fedora 45](#fedora-44-and-fedora-45)
  - [RPM Package Build (Recommended)](#rpm-package-build-recommended)
  - [Manual Source Build](#manual-source-build)
- [Ubuntu 24.04 and 26.04 LTS](#ubuntu-2404-and-2604-lts)
  - [DEB Package Build (Recommended)](#deb-package-build-recommended)
  - [Manual Source Build (Ubuntu 26.04 / 24.04)](#manual-source-build-ubuntu-2604--2404)
- [Nix / NixOS](#nix--nixos)
- [AppImage (Portable Linux x86_64)](#appimage-portable-linux-x86_64)
- [macOS (Apple Silicon)](#macos-apple-silicon)
- [Installed Files](#installed-files)

## Getting the Source

Clone the repository with its `wallpaper-engine-renderer` submodule and enter the project directory:

```bash
git clone --recurse-submodules https://github.com/Aromatic05/we-layerd.git
cd we-layerd
```

If you already cloned the repository without `--recurse-submodules`, initialize the submodules inside `we-layerd`:

```bash
cd we-layerd
git submodule update --init --recursive
```

All commands below assume you are running inside the `we-layerd` repository root unless noted otherwise.

## Arch Linux (Recommended: PKGBUILD)

### Build & Install with `makepkg` (Recommended)

For Arch Linux and Arch-based distributions, building a native `pacman` package with the repository's `PKGBUILD` is the cleanest option—it tracks all installed binaries (`we-layerd`, `we-gui`, `we-workshop-helper`), the systemd user service, desktop entry, and GNOME extension so you can upgrade or uninstall cleanly with `pacman`.

> Make sure `base-devel`, `git`, and the `cef` package (available via AUR or community repositories) are available before running `makepkg`.

```bash
git clone https://github.com/Aromatic05/we-layerd.git
cd we-layerd/package/archlinux
makepkg -si
```

To uninstall later:

```bash
sudo pacman -Rns we-layerd-git
```

### Manual Source Build (Developers)

Install dependencies:

```bash
sudo pacman -S --needed \
  rustup gcc cmake pkgconf git \
  wayland wayland-protocols libxkbcommon \
  gtk3 xdotool \
  vulkan-headers vulkan-icd-loader mesa libglvnd libdrm libva \
  gstreamer gst-libav gst-plugins-base-libs gst-plugins-bad-libs gst-plugins-good \
  lz4 pango fontconfig freetype2 \
  directx-shader-compiler cef
```

Build and install to `~/.local` (default prefix):

```bash
cd we-layerd
git submodule update --init --recursive
cargo build --locked --workspace --release
cargo xtask install
```

Or install system-wide under `/usr`:

```bash
WE_LAYERD_INSTALL_PREFIX=/usr cargo build --locked --workspace --release
sudo cargo xtask install --prefix /usr
```

Uninstall files installed by `xtask`:

```bash
cargo xtask uninstall
# or for /usr:
sudo cargo xtask uninstall --prefix /usr
```

## Fedora 44 and Fedora 45

### RPM Package Build (Recommended)

Install build and RPM packaging dependencies:

```bash
sudo dnf install \
  gcc-c++ cmake pkgconf-pkg-config git curl ca-certificates \
  rust cargo rpm-build rpmdevtools \
  wayland-devel wayland-protocols-devel libxkbcommon-devel \
  gtk3-devel \
  lz4-devel pango-devel fontconfig-devel freetype-devel \
  vulkan-loader-devel vulkan-headers mesa-libGL-devel \
  libatomic libdrm-devel libva-devel \
  gstreamer1-devel gstreamer1-plugins-base-devel \
  gstreamer1-plugins-bad-free-devel \
  cef cef-devel libxdo-devel xdotool patchelf
```

From the `we-layerd` repository root, build and install the RPM:

```bash
cd we-layerd
package/fedora/build.sh
sudo dnf install package/fedora/out/RPMS/x86_64/we-layerd-*.rpm
```

Built packages are written to `package/fedora/out/RPMS/x86_64/` and `package/fedora/out/SRPMS/`. The RPM uses Fedora's system CEF and bundles the pinned DXC runtime under `/usr/lib/we-layerd/dxc`.

### Manual Source Build

With the dependencies above installed, fetch DXC and build from the repository root:

```bash
cd we-layerd
package/common/fetch-dependencies.sh dxc
source package/common/versions.env

mkdir -p .deps/dxc
tar -xzf "${WE_LAYERD_DOWNLOAD_CACHE}/${DXC_ARCHIVE}" -C .deps/dxc

export CMAKE_PREFIX_PATH="$PWD/.deps/dxc"
export PATH="$PWD/.deps/dxc/bin:$PATH"
export WE_LAYERD_INSTALL_PREFIX=/usr

git submodule update --init --recursive
cargo build --locked --workspace --release
```

Pinned versions, URLs, and SHA-256 checksums live in `package/common/versions.env`.

## Ubuntu 24.04 and 26.04 LTS

### DEB Package Build (Recommended)

Install build and DEB packaging dependencies:

```bash
sudo apt update
sudo apt install \
  build-essential cmake pkg-config git curl ca-certificates \
  debhelper devscripts dpkg-dev fakeroot patchelf \
  libwayland-dev wayland-protocols libxkbcommon-dev \
  libgtk-3-dev \
  liblz4-dev libpango1.0-dev libfontconfig1-dev libfreetype-dev \
  libvulkan-dev libgl-dev libdrm-dev libva-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  libgstreamer-plugins-bad1.0-dev \
  libxdo-dev xdotool
```

- **Ubuntu 26.04 LTS:** `sudo apt install rustc cargo`
- **Ubuntu 24.04 LTS:** Install a current Rust toolchain via `rustup`:
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  rustup default stable
  ```

From the `we-layerd` repository root, build and install the `.deb`:

```bash
cd we-layerd
package/ubuntu/build.sh
sudo apt install ./package/ubuntu/out/we-layerd_*.deb
```

The DEB bundles pinned CEF (`/usr/lib/cef`) and DXC (`/usr/lib/we-layerd/dxc`) runtimes with clean `$ORIGIN` rpaths.

### Manual Source Build (Ubuntu 26.04 / 24.04)

With the dependencies and Rust toolchain installed:

```bash
cd we-layerd
package/common/fetch-dependencies.sh all
source package/common/versions.env

mkdir -p .deps/cef .deps/dxc
tar -xjf "${WE_LAYERD_DOWNLOAD_CACHE}/${CEF_ARCHIVE}" -C .deps/cef --strip-components=1
tar -xzf "${WE_LAYERD_DOWNLOAD_CACHE}/${DXC_ARCHIVE}" -C .deps/dxc

export CEF_ROOT="$PWD/.deps/cef"
export CMAKE_PREFIX_PATH="$PWD/.deps/dxc"
export PATH="$PWD/.deps/dxc/bin:$PATH"
export WE_LAYERD_INSTALL_PREFIX=/usr

git submodule update --init --recursive
cargo build --locked --workspace --release
```

## Nix / NixOS

The repository provides a Nix flake (`flake.nix`) with a package, development shell, and NixOS module.

Build or enter a dev shell:

```bash
cd we-layerd
nix build
nix develop
```

Enable in your NixOS flake configuration:

```nix
{
  inputs.we-layerd.url = "github:Aromatic05/we-layerd";

  outputs = { nixpkgs, we-layerd, ... }: {
    nixosConfigurations.my-host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        we-layerd.nixosModules.default
        {
          services.we-layerd.enable = true;
        }
      ];
    };
  };
}
```

## AppImage (Portable Linux x86_64)

Build on Ubuntu 24.04 (or another older glibc baseline) so the resulting AppImage remains portable across distributions.

Install the Ubuntu 24.04 build dependencies, current Rust via `rustup`, and GStreamer runtime plugins:

```bash
sudo apt install \
  file binutils patchelf xdotool \
  gstreamer1.0-tools gstreamer1.0-libav \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad
```

From the `we-layerd` repository root:

```bash
cd we-layerd
package/appimage/build.sh
```

Output: `package/appimage/out/we-layerd-<version>-x86_64.AppImage`.

Usage:

```bash
# Launch GUI
./we-layerd-*.AppImage

# Run daemon CLI commands
./we-layerd-*.AppImage --cli doctor

# Install bundled GNOME Shell extension for the current user
./we-layerd-*.AppImage --install-gnome-extension

# Install bundled KDE Plasma 6 wallpaper plugin for the current user
./we-layerd-*.AppImage --install-plasma-plugin
```

The AppImage intentionally excludes host glibc, the dynamic loader, and host OpenGL/Vulkan/VA-API drivers so the native renderer uses the host graphics stack.

## macOS (Apple Silicon)

Requires **Apple Silicon** and **macOS 13.0 or later**.

### Prerequisites

1. Install Xcode Command Line Tools:
   ```bash
   xcode-select --install
   ```
2. Install Rust (`rustup`), CMake, and `lz4` (via Homebrew):
   ```bash
   brew install cmake lz4
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
3. Install the **LunarG Vulkan SDK for macOS** (provides `libvulkan.1.dylib`, `libMoltenVK.dylib`, and `libdxcompiler.dylib`), or place it at `.deps/vulkan-sdk/macOS/` (or set `VULKAN_SDK_LIB` to its `lib` directory).

### Build & Package `.app` / `.dmg`

1. Clone and enter the repository:
   ```bash
   git clone --recurse-submodules https://github.com/Aromatic05/we-layerd.git
   cd we-layerd
   ```
2. Configure and build the native renderer into `target/macos-renderer-build`:
   ```bash
   cmake -S third_party/wallpaper-engine-renderer -B target/macos-renderer-build \
     -DCMAKE_BUILD_TYPE=Release \
     -DCMAKE_CXX_FLAGS="-D__EMULATE_UUID=1" \
     -DBUILD_TESTING=OFF \
     -DHANABI_BUILD_VENDORED_DXC=OFF
   cmake --build target/macos-renderer-build --target wallpaper-engine-renderer --parallel "$(sysctl -n hw.ncpu)"
   ```
3. Build `we-layerd` and `we-gui`, and bundle a self-contained **WE Layerd.app** (and optional `.dmg`):
   ```bash
   package/macos/build.sh --release --dmg
   ```

Output is written to `package/macos/out/WE Layerd.app` (and `.dmg` when `--dmg` is passed). The bundle embeds `we-gui`, `we-layerd`, `we-workshop-helper`, `libwallpaper-engine-renderer.dylib`, Vulkan, MoltenVK, DXC, and `lz4` with no external runtime dependencies.

## Installed Files

Native Linux packages (Arch, Fedora, Ubuntu) install:

```text
/usr/bin/we-layerd
/usr/bin/we-gui
/usr/bin/we-workshop-helper
/usr/lib/libwallpaper-engine-renderer.so
/usr/lib/we-cef-helper
/usr/lib/systemd/user/we-layerd.service
/usr/share/applications/we-gui.desktop
/usr/share/icons/hicolor/scalable/apps/we-gui.svg
/usr/share/gnome-shell/extensions/we-layerd@aromatic/
/usr/share/plasma/wallpapers/io.github.weLayerd.plasma/
```

Fedora additionally bundles `/usr/lib/we-layerd/dxc`, and Ubuntu bundles both `/usr/lib/we-layerd/dxc` and `/usr/lib/cef`.
