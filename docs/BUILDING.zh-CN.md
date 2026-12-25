# 构建与安装指南

本文档涵盖 Linux 与 macOS 下的发行版原生打包、独立安装包构建以及源码编译步骤。

> **想直接下载预编译包？** Fedora `.rpm`、Ubuntu `.deb` 与 Linux x86_64 AppImage 可直接从 [GitHub Releases](https://github.com/Aromatic05/we-layerd/releases) 获取，无需手动编译。

## 目录

- [获取源码](#获取源码)
- [Arch Linux（推荐 PKGBUILD）](#arch-linux推荐-pkgbuild)
  - [使用 `makepkg` 打包并安装（推荐）](#使用-makepkg-打包并安装推荐)
  - [手动源码编译（开发者）](#手动源码编译开发者)
- [Fedora 44 与 45](#fedora-44-与-45)
  - [构建并安装 RPM 包（推荐）](#构建并安装-rpm-包推荐)
  - [手动源码编译](#手动源码编译)
- [Ubuntu 24.04 与 26.04 LTS](#ubuntu-2404-与-2604-lts)
  - [构建并安装 DEB 包（推荐）](#构建并安装-deb-包推荐)
  - [手动源码编译（Ubuntu 26.04 / 24.04）](#手动源码编译ubuntu-2604--2404)
- [Nix / NixOS](#nix--nixos)
- [AppImage（便携版 Linux x86_64）](#appimage便携版-linux-x86_64)
- [macOS（Apple Silicon）](#macosapple-silicon)
- [安装文件清单](#安装文件清单)

## 获取源码

克隆仓库（包含 `wallpaper-engine-renderer` 子模块）并进入项目目录：

```bash
git clone --recurse-submodules https://github.com/Aromatic05/we-layerd.git
cd we-layerd
```

如果你之前克隆时没有加 `--recurse-submodules`，请在仓库目录内补齐子模块：

```bash
cd we-layerd
git submodule update --init --recursive
```

如无特别说明，下文命令均默认在 `we-layerd` 仓库根目录执行。

## Arch Linux（推荐 PKGBUILD）

### 使用 `makepkg` 打包并安装（推荐）

在 Arch Linux 及衍生发行版上，**推荐使用仓库内置的 `PKGBUILD` 打包并通过 `pacman` 安装**。这种方式会自动安装并统一管理所有文件（`we-layerd`、`we-gui`、`we-workshop-helper`、systemd 用户服务、桌面图标和 GNOME 扩展），后续升级或卸载都很干净。

> 运行 `makepkg` 前请确保已安装 `base-devel`、`git`，且可以安装 `cef`（来自 AUR 或 archlinuxcn 等社区源）。

```bash
git clone https://github.com/Aromatic05/we-layerd.git
cd we-layerd/package/archlinux
makepkg -si
```

如需卸载：

```bash
sudo pacman -Rns we-layerd-git
```

### 手动源码编译（开发者）

安装构建与运行依赖：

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

编译并安装到 `~/.local`（默认前缀）：

```bash
cd we-layerd
git submodule update --init --recursive
cargo build --locked --workspace --release
cargo xtask install
```

如需系统级安装到 `/usr`：

```bash
WE_LAYERD_INSTALL_PREFIX=/usr cargo build --locked --workspace --release
sudo cargo xtask install --prefix /usr
```

卸载 `xtask` 安装的文件：

```bash
cargo xtask uninstall
# 或卸载 /usr 安装：
sudo cargo xtask uninstall --prefix /usr
```

## Fedora 44 与 45

### 构建并安装 RPM 包（推荐）

安装编译与 RPM 打包依赖：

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

在仓库根目录执行打包并安装：

```bash
cd we-layerd
package/fedora/build.sh
sudo dnf install package/fedora/out/RPMS/x86_64/we-layerd-*.rpm
```

产物位于 `package/fedora/out/RPMS/x86_64/` 和 `package/fedora/out/SRPMS/`。RPM 包直接使用 Fedora 系统 CEF，并将固定版本的 DXC 打包到 `/usr/lib/we-layerd/dxc`。

### 手动源码编译

安装上述依赖后，拉取 DXC 并编译：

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

固定依赖版本、下载地址与 SHA-256 校验值均定义在 `package/common/versions.env`。

## Ubuntu 24.04 与 26.04 LTS

### 构建并安装 DEB 包（推荐）

安装编译与 DEB 打包依赖：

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

- **Ubuntu 26.04 LTS**：执行 `sudo apt install rustc cargo`
- **Ubuntu 24.04 LTS**：需要通过 `rustup` 安装新版 Rust：
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  rustup default stable
  ```

在仓库根目录执行打包并安装：

```bash
cd we-layerd
package/ubuntu/build.sh
sudo apt install ./package/ubuntu/out/we-layerd_*.deb
```

DEB 包内置固定版本的 CEF（`/usr/lib/cef`）与 DXC（`/usr/lib/we-layerd/dxc`），并使用干净的 `$ORIGIN` 运行时搜索路径。

### 手动源码编译（Ubuntu 26.04 / 24.04）

安装好上述依赖与 Rust 工具链后执行：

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

仓库提供完整的 Nix Flake（`flake.nix`），包含软件包、开发环境与 NixOS 模块。

构建或进入开发环境：

```bash
cd we-layerd
nix build
nix develop
```

在 NixOS Flake 配置中启用：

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

## AppImage（便携版 Linux x86_64）

建议在 Ubuntu 24.04（或较旧 glibc 基线）上构建，以保证产物可在更多发行版上运行。

安装 Ubuntu 24.04 编译依赖、通过 `rustup` 安装最新版 Rust，再补齐 GStreamer 运行时插件：

```bash
sudo apt install \
  file binutils patchelf xdotool \
  gstreamer1.0-tools gstreamer1.0-libav \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad
```

在仓库根目录执行：

```bash
cd we-layerd
package/appimage/build.sh
```

产物输出到 `package/appimage/out/we-layerd-<version>-x86_64.AppImage`。

常用启动参数：

```bash
# 启动图形界面
./we-layerd-*.AppImage

# 调用守护进程 CLI
./we-layerd-*.AppImage --cli doctor

# 为当前用户安装随包的 GNOME Shell 扩展
./we-layerd-*.AppImage --install-gnome-extension

# 为当前用户安装随包的 KDE Plasma 6 壁纸插件
./we-layerd-*.AppImage --install-plasma-plugin
```

AppImage 有意排除宿主机 glibc、动态加载器和 OpenGL/Vulkan/VA-API 驱动，以便原生渲染器直接使用宿主机图形栈。

## macOS（Apple Silicon）

需要 **Apple Silicon 芯片**与 **macOS 13.0 及以上系统**。

### 前置依赖

1. 安装 Xcode 命令行工具：
   ```bash
   xcode-select --install
   ```
2. 通过 Homebrew 安装 CMake 与 `lz4`，并安装 Rust（`rustup`）：
   ```bash
   brew install cmake lz4
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
3. 安装 **LunarG Vulkan SDK for macOS**（提供 `libvulkan.1.dylib`、`libMoltenVK.dylib`、`libdxcompiler.dylib`），并放在 `.deps/vulkan-sdk/macOS/`（或通过 `VULKAN_SDK_LIB` 指向其 `lib` 目录）。

### 构建并打包 `.app` / `.dmg`

1. 克隆仓库并进入目录：
   ```bash
   git clone --recurse-submodules https://github.com/Aromatic05/we-layerd.git
   cd we-layerd
   ```
2. 配置并编译渲染器到 `target/macos-renderer-build`：
   ```bash
   cmake -S third_party/wallpaper-engine-renderer -B target/macos-renderer-build \
     -DCMAKE_BUILD_TYPE=Release \
     -DCMAKE_CXX_FLAGS="-D__EMULATE_UUID=1" \
     -DBUILD_TESTING=OFF \
     -DHANABI_BUILD_VENDORED_DXC=OFF
   cmake --build target/macos-renderer-build --target wallpaper-engine-renderer --parallel "$(sysctl -n hw.ncpu)"
   ```
3. 编译 `we-layerd` 与 `we-gui`，并打包独立 **WE Layerd.app**（加 `--dmg` 同时生成 `.dmg`）：
   ```bash
   package/macos/build.sh --release --dmg
   ```

产物位于 `package/macos/out/WE Layerd.app`（及 `.dmg`）。打包结果内置 `we-gui`、`we-layerd`、`we-workshop-helper`、`libwallpaper-engine-renderer.dylib`、Vulkan、MoltenVK、DXC 与 `lz4`，无外部运行时依赖。

## 安装文件清单

Linux 原生包（Arch、Fedora、Ubuntu）安装的核心路径如下：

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

其中 Fedora 额外包含 `/usr/lib/we-layerd/dxc`，Ubuntu 额外包含 `/usr/lib/we-layerd/dxc` 与 `/usr/lib/cef`。
