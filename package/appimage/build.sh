#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/../.." && pwd)"
common_dir="${repo_root}/package/common"
out_dir="${script_dir}/out"
work_dir="${out_dir}/work"
appdir="${out_dir}/we-layerd.AppDir"
vendor_dir="${out_dir}/vendor"
tools_dir="${out_dir}/tools"
version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "${repo_root}/Cargo.toml" | head -n1)"
architecture="$(uname -m)"
prebuilt_root="${WE_LAYERD_PREBUILT_ROOT:-}"

if [[ "${architecture}" != "x86_64" ]]; then
  printf 'AppImage packaging currently supports x86_64 only; got %s\n' "${architecture}" >&2
  exit 1
fi

for command in cargo cmake curl ffmpeg file find gcc grep gst-inspect-1.0 gst-launch-1.0 install patchelf readelf sha256sum strip tar; do
  if ! command -v "${command}" >/dev/null 2>&1; then
    printf 'Missing required command: %s\n' "${command}" >&2
    exit 1
  fi
done

# shellcheck source=../common/versions.env
source "${common_dir}/versions.env"
"${common_dir}/fetch-dependencies.sh" appimage
linuxdeploy="${WE_LAYERD_DOWNLOAD_CACHE}/${LINUXDEPLOY_ARCHIVE}"
appimage_runtime="${WE_LAYERD_DOWNLOAD_CACHE}/${APPIMAGE_RUNTIME_ARCHIVE}"
chmod 0755 "${linuxdeploy}" "${appimage_runtime}"

rm -rf "${out_dir}"
mkdir -p "${work_dir}" "${vendor_dir}/cef" "${vendor_dir}/dxc" "${appdir}" "${tools_dir}"

source_dir="${work_dir}/we-layerd-${version}"
if [[ -n "${prebuilt_root}" ]]; then
  mkdir -p "${source_dir}"
  tar \
    --exclude-vcs \
    --exclude='./target' \
    --exclude='./.deps' \
    --exclude='./var' \
    --exclude='./package/source-out' \
    --exclude='./package/fedora/out' \
    --exclude='./package/appimage/out' \
    --exclude='./package/ubuntu/out' \
    -C "${repo_root}" -cf - . | tar -C "${source_dir}" -xf -
else
  source_archive="$("${common_dir}/prepare-source.sh" "${work_dir}")"
  tar -xJf "${source_archive}" -C "${work_dir}"
fi

tar -xjf "${WE_LAYERD_DOWNLOAD_CACHE}/${CEF_ARCHIVE}" \
  -C "${vendor_dir}/cef" --strip-components=1
tar -xzf "${WE_LAYERD_DOWNLOAD_CACHE}/${APPIMAGE_DXC_ARCHIVE}" \
  -C "${vendor_dir}/dxc"

export CEF_ROOT="${vendor_dir}/cef"
export DXC_ROOT="${vendor_dir}/dxc"
export CMAKE_PREFIX_PATH="${DXC_ROOT}"
export PATH="${DXC_ROOT}/bin:${PATH}"
export WE_LAYERD_INSTALL_PREFIX=/usr
export CARGO_NET_OFFLINE=true

if [[ -n "${prebuilt_root}" ]]; then
  for artifact in \
    "${prebuilt_root}/bin/we-layerd" \
    "${prebuilt_root}/bin/we-gui" \
    "${prebuilt_root}/bin/we-workshop-helper" \
    "${prebuilt_root}/lib/libwallpaper-engine-renderer.so" \
    "${prebuilt_root}/lib/we-cef-helper"; do
    if [[ ! -f "${artifact}" ]]; then
      printf 'Missing prebuilt release artifact: %s\n' "${artifact}" >&2
      exit 1
    fi
  done
  binary_root="${prebuilt_root}/bin"
  native_root="${prebuilt_root}/lib"
else
  (
    cd "${source_dir}"
    cargo build --frozen --offline --release -p we-layerd -p we-gui -p we-workshop
  )
  binary_root="${source_dir}/target/release"
  native_root="${source_dir}/target/we-renderer-upstream/install/lib"
fi

install -Dm0755 "${binary_root}/we-layerd" "${appdir}/usr/bin/we-layerd"
install -Dm0755 "${binary_root}/we-gui" "${appdir}/usr/bin/we-gui"
install -Dm0755 "${binary_root}/we-workshop-helper" "${appdir}/usr/bin/we-workshop-helper"
install -Dm0755 \
  "${native_root}/libwallpaper-engine-renderer.so" \
  "${appdir}/usr/lib/libwallpaper-engine-renderer.so"
install -Dm0755 \
  "${native_root}/we-cef-helper" \
  "${appdir}/usr/lib/we-cef-helper"

install -d "${appdir}/usr/lib/we-layerd/dxc"
install -m0755 "${vendor_dir}/dxc/lib/libdxcompiler.so" \
  "${appdir}/usr/lib/we-layerd/dxc/libdxcompiler.so"
install -m0755 "${vendor_dir}/dxc/lib/libdxil.so" \
  "${appdir}/usr/lib/we-layerd/dxc/libdxil.so"

install -d "${appdir}/usr/lib/cef"
cp -a "${vendor_dir}/cef/Release/." "${appdir}/usr/lib/cef/"
cp -a "${vendor_dir}/cef/Resources/." "${appdir}/usr/lib/cef/"
rm -f "${appdir}/usr/lib/cef/chrome-sandbox"

install -d "${appdir}/usr/share/we-layerd/gnome-shell-extension"
cp -a "${source_dir}/contrib/gnome-shell-extension/we-layerd@aromatic" \
  "${appdir}/usr/share/we-layerd/gnome-shell-extension/"

plasma_build_dir="${work_dir}/plasma-plugin-build"
plasma_cmake_args=(
  -S "${source_dir}/contrib/plasma-wallpaper-plugin"
  -B "${plasma_build_dir}"
  -DCMAKE_BUILD_TYPE=Release
  -DWE_PLASMA_BUILD_TESTS=OFF
)
if command -v ninja >/dev/null 2>&1; then
  plasma_cmake_args=(-G Ninja "${plasma_cmake_args[@]}")
fi
cmake "${plasma_cmake_args[@]}"
cmake --build "${plasma_build_dir}" --parallel "${CMAKE_BUILD_PARALLEL_LEVEL:-$(nproc)}"
plasma_staged="${plasma_build_dir}/staged/io.github.weLayerd.plasma"
plasma_so="${plasma_staged}/contents/ui/plugin/libwe_plasma_plugin.so"
strip --strip-unneeded "${plasma_so}"
"${source_dir}/contrib/plasma-wallpaper-plugin/tests/check_public_abi.sh" "${plasma_so}"
install -d "${appdir}/usr/share/we-layerd/plasma-wallpaper-plugin"
cp -a "${plasma_staged}" "${appdir}/usr/share/we-layerd/plasma-wallpaper-plugin/"

install -Dm0644 "${vendor_dir}/cef/LICENSE.txt" \
  "${appdir}/usr/share/licenses/we-layerd/CEF-LICENSE.txt"
install -Dm0644 "${vendor_dir}/dxc/LICENSE-MS.txt" \
  "${appdir}/usr/share/licenses/we-layerd/DXC-LICENSE-MS.txt"
install -Dm0644 "${vendor_dir}/dxc/LICENSE-LLVM.txt" \
  "${appdir}/usr/share/licenses/we-layerd/DXC-LICENSE-LLVM.txt"
install -Dm0644 "${source_dir}/LICENSE" \
  "${appdir}/usr/share/licenses/we-layerd/LICENSE"
install -Dm0644 "${source_dir}/third_party/wallpaper-engine-renderer/LICENSE" \
  "${appdir}/usr/share/licenses/we-layerd/RENDERER-LICENSE"

multiarch="$(gcc -print-multiarch)"
nss_library_dir="${NSS_LIBRARY_DIR:-/usr/lib/${multiarch}}"
nss_modules=(
  libfreebl3.so
  libfreeblpriv3.so
  libnssckbi.so
  libnssdbm3.so
  libsoftokn3.so
)
nss_deploy_args=()
for module in "${nss_modules[@]}"; do
  module_path=""
  if [[ -f "${nss_library_dir}/${module}" ]]; then
    module_path="${nss_library_dir}/${module}"
  elif [[ -f "${nss_library_dir}/nss/${module}" ]]; then
    module_path="${nss_library_dir}/nss/${module}"
  else
    printf 'Required NSS runtime module not found: %s (also checked %s)\n' \
      "${nss_library_dir}/${module}" "${nss_library_dir}/nss/${module}" >&2
    exit 1
  fi
  install -Dm0755 "${module_path}" "${appdir}/usr/lib/${module}"
  nss_deploy_args+=(--deploy-deps-only "${appdir}/usr/lib/${module}")
done

# winit's xkbcommon-dl opens libxkbcommon-x11.so.0 via dlopen on X11, which is not
# installed by default on minimal Ubuntu containers. Bundle a matched fallback trio
# in a private subdirectory that AppRun enables only when the host lacks
# libxkbcommon-x11.so.0, avoiding ABI mismatches with newer host libxkbcommon.
xkb_lib="/usr/lib/${multiarch}/libxkbcommon.so.0"
xkb_x11_lib="/usr/lib/${multiarch}/libxkbcommon-x11.so.0"
xcb_xkb_lib="/usr/lib/${multiarch}/libxcb-xkb.so.1"
if [[ ! -f "${xkb_lib}" || ! -f "${xkb_x11_lib}" || ! -f "${xcb_xkb_lib}" ]]; then
  printf 'Required XKB-X11 fallback libraries not found: %s / %s / %s\n' \
    "${xkb_lib}" "${xkb_x11_lib}" "${xcb_xkb_lib}" >&2
  exit 1
fi
install -Dm0755 "${xkb_lib}" "${appdir}/usr/lib/we-layerd/xkb-fallback/libxkbcommon.so.0"
install -Dm0755 "${xkb_x11_lib}" "${appdir}/usr/lib/we-layerd/xkb-fallback/libxkbcommon-x11.so.0"
install -Dm0755 "${xcb_xkb_lib}" "${appdir}/usr/lib/we-layerd/xkb-fallback/libxcb-xkb.so.1"

if [[ -n "${WE_LAYERD_APPIMAGE_GST_PREFIX:-}" ]]; then
  gstreamer_plugins_dir="${GSTREAMER_PLUGINS_DIR:-${WE_LAYERD_APPIMAGE_GST_PREFIX}/lib/gstreamer-1.0}"
  gstreamer_helpers_dir="${GSTREAMER_HELPERS_DIR:-${WE_LAYERD_APPIMAGE_GST_PREFIX}/libexec/gstreamer-1.0}"
  export PATH="${WE_LAYERD_APPIMAGE_GST_PREFIX}/bin:${PATH}"
  export LD_LIBRARY_PATH="${WE_LAYERD_APPIMAGE_GST_PREFIX}/lib${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
else
  gstreamer_plugins_dir="${GSTREAMER_PLUGINS_DIR:-/usr/lib/${multiarch}/gstreamer-1.0}"
  gstreamer_helpers_dir="${GSTREAMER_HELPERS_DIR:-/usr/lib/${multiarch}/gstreamer1.0/gstreamer-1.0}"
fi
if [[ ! -d "${gstreamer_plugins_dir}" ]]; then
  printf 'GStreamer plugin directory not found: %s\n' "${gstreamer_plugins_dir}" >&2
  exit 1
fi
if [[ ! -x "${gstreamer_helpers_dir}/gst-plugin-scanner" ]]; then
  printf 'GStreamer plugin scanner not found: %s\n' "${gstreamer_helpers_dir}/gst-plugin-scanner" >&2
  exit 1
fi
install -d "${appdir}/usr/lib/gstreamer-1.0" \
  "${appdir}/usr/lib/gstreamer1.0/gstreamer-1.0"
required_gstreamer_plugins=(
  libgstapp.so
  libgstalsa.so
  libgstaudioconvert.so
  libgstaudioparsers.so
  libgstaudioresample.so
  libgstautodetect.so
  libgstcoreelements.so
  libgstdeinterlace.so
  libgstgio.so
  libgstisomp4.so
  libgstlibav.so
  libgstplayback.so
  libgstpulseaudio.so
  libgsttypefindfunctions.so
  libgstvideobox.so
  libgstvideocrop.so
  libgstvideofilter.so
  libgstvideoparsersbad.so
  libgstvolume.so
)
if [[ -f "${gstreamer_plugins_dir}/libgstvideoconvertscale.so" ]]; then
  required_gstreamer_plugins+=(libgstvideoconvertscale.so)
else
  required_gstreamer_plugins+=(libgstvideoconvert.so libgstvideoscale.so)
fi
optional_gstreamer_plugins=(
  libgstva.so
)
if [[ -n "${WE_LAYERD_APPIMAGE_GST_PREFIX:-}" ]]; then
  required_gstreamer_plugins+=(libgstva.so)
  optional_gstreamer_plugins=()
fi
for plugin in "${required_gstreamer_plugins[@]}"; do
  if [[ ! -f "${gstreamer_plugins_dir}/${plugin}" ]]; then
    printf 'Required GStreamer plugin not found: %s\n' "${gstreamer_plugins_dir}/${plugin}" >&2
    exit 1
  fi
  cp -a "${gstreamer_plugins_dir}/${plugin}" "${appdir}/usr/lib/gstreamer-1.0/"
done
for plugin in "${optional_gstreamer_plugins[@]}"; do
  if [[ -f "${gstreamer_plugins_dir}/${plugin}" ]]; then
    cp -a "${gstreamer_plugins_dir}/${plugin}" "${appdir}/usr/lib/gstreamer-1.0/"
  fi
done
install -m0755 "${gstreamer_helpers_dir}/gst-plugin-scanner" \
  "${appdir}/usr/lib/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner"
if [[ -x "${gstreamer_helpers_dir}/gst-ptp-helper" ]]; then
  install -m0755 "${gstreamer_helpers_dir}/gst-ptp-helper" \
    "${appdir}/usr/lib/gstreamer1.0/gstreamer-1.0/gst-ptp-helper"
fi

# Remove the very large debug sections from pinned upstream binary distributions.
strip --strip-unneeded \
  "${appdir}/usr/lib/cef/libcef.so" \
  "${appdir}/usr/lib/cef/libEGL.so" \
  "${appdir}/usr/lib/cef/libGLESv2.so" \
  "${appdir}/usr/lib/cef/libvk_swiftshader.so" \
  "${appdir}/usr/lib/cef/libvulkan.so.1" \
  "${appdir}/usr/lib/we-layerd/dxc/libdxcompiler.so" \
  "${appdir}/usr/lib/we-layerd/dxc/libdxil.so"

exclude_args=()
while IFS= read -r pattern; do
  [[ -z "${pattern}" || "${pattern}" == \#* ]] && continue
  exclude_args+=(--exclude-library "${pattern}")
done < "${script_dir}/excluded-libraries.txt"

export LD_LIBRARY_PATH="${appdir}/usr/lib:${appdir}/usr/lib/cef:${appdir}/usr/lib/we-layerd/dxc${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
APPIMAGE_EXTRACT_AND_RUN=1 "${linuxdeploy}" \
  --appdir "${appdir}" \
  --deploy-deps-only "${appdir}/usr/bin" \
  --deploy-deps-only "${appdir}/usr/lib/libwallpaper-engine-renderer.so" \
  --deploy-deps-only "${appdir}/usr/lib/we-cef-helper" \
  --deploy-deps-only "${appdir}/usr/lib/cef/libcef.so" \
  --deploy-deps-only "${appdir}/usr/lib/gstreamer-1.0" \
  --deploy-deps-only "${appdir}/usr/lib/gstreamer1.0" \
  "${nss_deploy_args[@]}" \
  --desktop-file "${source_dir}/apps/we-gui/assets/we-gui.desktop" \
  --icon-file "${source_dir}/apps/we-gui/assets/we-gui-logo.svg" \
  --icon-filename we-gui \
  --custom-apprun "${script_dir}/AppRun" \
  "${exclude_args[@]}"

# linuxdeploy may normalize RUNPATH. Reapply the private runtime layout explicitly.
patchelf --set-rpath '$ORIGIN:$ORIGIN/we-layerd/dxc' \
  "${appdir}/usr/lib/libwallpaper-engine-renderer.so"
patchelf --set-rpath '$ORIGIN:$ORIGIN/cef' \
  "${appdir}/usr/lib/we-cef-helper"
patchelf --set-rpath '$ORIGIN:$ORIGIN/../..' \
  "${appdir}/usr/lib/we-layerd/xkb-fallback/libxkbcommon-x11.so.0"
find "${appdir}/usr/lib/gstreamer-1.0" -maxdepth 1 -type f -name '*.so' \
  -exec patchelf --set-rpath '$ORIGIN:$ORIGIN/..' {} \;
find "${appdir}/usr/lib/gstreamer1.0/gstreamer-1.0" -maxdepth 1 -type f \
  -exec sh -c 'file "$1" | grep -q ELF && patchelf --set-rpath '\''$ORIGIN/../..:$ORIGIN/../../..'\'' "$1" || true' sh {} \;

forbidden_name_regex='^(ld-linux[^/]*\.so(\..*)?|lib(c|pthread|dl|rt|m|resolv|util|anl|BrokenLocale)\.so(\..*)?|libnss_[^/]*\.so(\..*)?|lib(memusage|pcprofile|SegFault)\.so(\..*)?)$'
host_driver_abi_name_regex='^(lib(udev|ffi|elf|dw|unwind|zstd|lzma|xcb[^/]*|X11[^/]*|Xau|Xdmcp|Xext|Xrender|wayland-(client|server|cursor|egl)|xshmfence)\.so(\..*)?)$'
audit_no_glibc() {
  local tree="$1"
  local found
  found="$(find -L "${tree}" \( -type f -o -type l \) -printf '%f\n' | grep -E "${forbidden_name_regex}" || true)"
  if [[ -n "${found}" ]]; then
    printf 'Forbidden glibc or dynamic-loader files were bundled under %s:\n%s\n' \
      "${tree}" "${found}" >&2
    return 1
  fi
}

audit_no_host_driver_abi() {
  local tree="$1"
  local found
  found="$(find -L "${tree}/usr/lib" -maxdepth 1 \( -type f -o -type l \) -printf '%f\n' | \
    grep -E "${host_driver_abi_name_regex}" || true)"
  if [[ -n "${found}" ]]; then
    printf 'Host graphics driver ABI dependencies were bundled under %s/usr/lib:\n%s\n' \
      "${tree}" "${found}" >&2
    return 1
  fi
}

audit_no_host_graphics() {
  local tree="$1"
  local found
  found="$(find -L "${tree}/usr/lib" -maxdepth 1 \( -type f -o -type l \) -printf '%f\n' | \
    grep -E '^(lib(GL|EGL|GLES|OpenGL|glapi|drm|gbm|vulkan|va|vdpau)[^/]*\.so(\..*)?)$' || true)"
  if [[ -n "${found}" ]]; then
    printf 'Host graphics loader or driver libraries were bundled under %s/usr/lib:\n%s\n' \
      "${tree}" "${found}" >&2
    return 1
  fi
}

audit_no_executable_stack() {
  local tree="$1"
  local path
  local state
  local failed=0
  while IFS= read -r -d '' path; do
    if ! file -b "${path}" | grep -q '^ELF '; then
      continue
    fi
    state="$(patchelf --print-execstack "${path}" 2>/dev/null || true)"
    if [[ "${state}" == 'execstack: X' ]]; then
      printf 'ELF file requests an executable stack: %s\n' "${path}" >&2
      failed=1
    fi
  done < <(find -L "${tree}" -type f -print0)
  return "${failed}"
}

audit_bundled_gstreamer_closure() {
  local tree="$1"
  local target
  local dependency
  local resolved
  local failed=0
  local targets=(
    "${tree}/usr/lib/libwallpaper-engine-renderer.so"
    "${tree}/usr/lib/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner"
  )
  while IFS= read -r -d '' target; do
    targets+=("${target}")
  done < <(find "${tree}/usr/lib/gstreamer-1.0" -maxdepth 1 -type f -name '*.so' -print0)

  for target in "${targets[@]}"; do
    while read -r dependency _ resolved _; do
      case "${dependency}" in
        libgst*.so*|libgstreamer*.so*)
          if [[ "${resolved}" != "${tree}/usr/lib/"* ]]; then
            printf 'GStreamer dependency escaped AppImage: %s -> %s (%s)\n' \
              "${dependency}" "${resolved}" "${target}" >&2
            failed=1
          fi
          ;;
      esac
    done < <(
      LD_LIBRARY_PATH="${tree}/usr/lib:${tree}/usr/lib/we-layerd/dxc" \
        ldd "${target}"
    )
  done
  return "${failed}"
}

smoke_test_apprun_xdg_data_dirs() {
  local probe_root="${tools_dir}/apprun-xdg-data-dirs-smoke"
  local actual
  local expected
  rm -rf "${probe_root}"
  mkdir -p \
    "${probe_root}/usr/bin" \
    "${probe_root}/usr/lib/we-layerd/dxc" \
    "${probe_root}/usr/share" \
    "${probe_root}/home/.cache"
  cat > "${probe_root}/usr/bin/we-layerd" <<'EOF'
#!/bin/sh
printf '%s\n' "${XDG_DATA_DIRS-}"
EOF
  chmod 0755 "${probe_root}/usr/bin/we-layerd"
  install -m0755 "${script_dir}/AppRun" "${probe_root}/AppRun"

  actual="$(
    env -u XDG_DATA_DIRS \
      HOME="${probe_root}/home" \
      APPDIR="${probe_root}" \
      "${probe_root}/AppRun" --cli
  )"
  expected="${probe_root}/usr/share:/usr/local/share:/usr/share"
  if [[ "${actual}" != "${expected}" ]]; then
    printf 'AppRun replaced the default XDG data directories: expected %s, got %s\n' \
      "${expected}" "${actual}" >&2
    return 1
  fi

  actual="$(
    XDG_DATA_DIRS='/opt/share:/srv/share' \
      HOME="${probe_root}/home" \
      APPDIR="${probe_root}" \
      "${probe_root}/AppRun" --cli
  )"
  expected="${probe_root}/usr/share:/opt/share:/srv/share"
  if [[ "${actual}" != "${expected}" ]]; then
    printf 'AppRun failed to preserve configured XDG data directories: expected %s, got %s\n' \
      "${expected}" "${actual}" >&2
    return 1
  fi

  # Verify host utilities (e.g. mkdir) run before LD_LIBRARY_PATH includes APPDIR/usr/lib.
  mkdir -p "${probe_root}/fake-bin"
  cat > "${probe_root}/fake-bin/mkdir" <<'EOF'
#!/bin/sh
case ":${LD_LIBRARY_PATH-}:" in
  *:"${APPDIR}/usr/lib":*)
    printf 'Host mkdir saw AppDir LD_LIBRARY_PATH: %s\n' "${LD_LIBRARY_PATH}" >&2
    exit 99
    ;;
esac
exec /bin/mkdir "$@"
EOF
  chmod 0755 "${probe_root}/fake-bin/mkdir"
  env -u LD_LIBRARY_PATH \
    PATH="${probe_root}/fake-bin:${PATH}" \
    HOME="${probe_root}/home" \
    APPDIR="${probe_root}" \
    "${probe_root}/AppRun" --cli >/dev/null
}

smoke_test_cef_helper_dlopen() {
  local helper="$1"
  local source_file="${tools_dir}/cef-helper-dlopen-smoke.c"
  local test_binary="${tools_dir}/cef-helper-dlopen-smoke"
  cat > "${source_file}" <<'EOF'
#include <dlfcn.h>
#include <stdio.h>

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    void* handle = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (handle == NULL) {
        fprintf(stderr, "dlopen failed for %s: %s\n", argv[1], dlerror());
        return 1;
    }
    if (dlsym(handle, "we_cef_get_host_api") == NULL) {
        fprintf(stderr, "we_cef_get_host_api is missing: %s\n", dlerror());
        dlclose(handle);
        return 1;
    }
    dlclose(handle);
    return 0;
}
EOF
  "${CC:-cc}" -O2 -o "${test_binary}" "${source_file}" -ldl
  "${test_binary}" "${helper}"
}

smoke_test_apprun_xdg_data_dirs
audit_no_glibc "${appdir}"
audit_no_host_driver_abi "${appdir}"
audit_no_host_graphics "${appdir}"
audit_no_executable_stack "${appdir}"
audit_bundled_gstreamer_closure "${appdir}"
smoke_test_cef_helper_dlopen "${appdir}/usr/lib/we-cef-helper"

gstreamer_registry="${out_dir}/gstreamer-build-check-registry.bin"
rm -f "${gstreamer_registry}"
gstreamer_environment=(
  "GST_REGISTRY_1_0=${gstreamer_registry}"
  "GST_PLUGIN_SYSTEM_PATH_1_0=${appdir}/usr/lib/gstreamer-1.0"
  "GST_PLUGIN_PATH_1_0=${appdir}/usr/lib/gstreamer-1.0"
  "GST_PLUGIN_SCANNER_1_0=${appdir}/usr/lib/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner"
)
for element in \
  filesrc queue qtdemux h264parse avdec_h264 avdec_aac decodebin \
  audioconvert audioresample volume autoaudiosink pulsesink alsasink \
  videoconvert videobalance videobox aspectratiocrop deinterlace appsink giostreamsrc; do
  env "${gstreamer_environment[@]}" gst-inspect-1.0 "${element}" >/dev/null
done

if [[ -e "${appdir}/usr/lib/gstreamer-1.0/libgstnvcodec.so" ]]; then
  printf 'NVIDIA codec plugin must not be bundled in the portable AppImage\n' >&2
  exit 1
fi

gstreamer_fixture="${tools_dir}/gstreamer-smoke.mp4"
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i 'testsrc2=size=64x64:rate=10' \
  -f lavfi -i 'sine=frequency=440:sample_rate=48000' \
  -t 1 -c:v libx264 -pix_fmt yuv420p -c:a aac -shortest \
  "${gstreamer_fixture}"
env "${gstreamer_environment[@]}" gst-launch-1.0 -q \
  playbin3 uri="file://${gstreamer_fixture}" \
  video-sink=fakesink audio-sink=fakesink
rm -f "${gstreamer_registry}"

(
  cd "${tools_dir}"
  "${linuxdeploy}" --appimage-extract >/dev/null
)
appimagetool="${tools_dir}/squashfs-root/plugins/linuxdeploy-plugin-appimage/usr/bin/appimagetool"
if [[ ! -x "${appimagetool}" ]]; then
  printf 'Pinned linuxdeploy does not contain appimagetool at: %s\n' "${appimagetool}" >&2
  exit 1
fi

output_appimage="${out_dir}/we-layerd-${version}-x86_64.AppImage"
rm -f "${output_appimage}"
ARCH=x86_64 "${appimagetool}" \
  --runtime-file "${appimage_runtime}" \
  "${appdir}" "${output_appimage}"
chmod 0755 "${output_appimage}"

extract_dir="$(mktemp -d)"
trap 'rm -rf "${extract_dir}"' EXIT
(
  cd "${extract_dir}"
  "${output_appimage}" --appimage-extract >/dev/null
)
audit_no_glibc "${extract_dir}/squashfs-root"
audit_no_host_driver_abi "${extract_dir}/squashfs-root"
audit_no_host_graphics "${extract_dir}/squashfs-root"
audit_no_executable_stack "${extract_dir}/squashfs-root"
smoke_test_cef_helper_dlopen "${extract_dir}/squashfs-root/usr/lib/we-cef-helper"
audit_bundled_gstreamer_closure "${extract_dir}/squashfs-root"

APPIMAGE_EXTRACT_AND_RUN=1 "${output_appimage}" --cli --help >/dev/null

plasma_smoke_home="$(mktemp -d)"
HOME="${plasma_smoke_home}" \
  XDG_DATA_HOME="${plasma_smoke_home}/.local/share" \
  APPIMAGE_EXTRACT_AND_RUN=1 \
  "${output_appimage}" --install-plasma-plugin >/dev/null
test -f "${plasma_smoke_home}/.local/share/plasma/wallpapers/io.github.weLayerd.plasma/metadata.json"
test -f "${plasma_smoke_home}/.local/share/plasma/wallpapers/io.github.weLayerd.plasma/contents/ui/plugin/libwe_plasma_plugin.so"
rm -rf "${plasma_smoke_home}"

poison_home="$(mktemp -d)"
mkdir -p "${poison_home}/.local/lib" "${poison_home}/.cache"
printf '%s\n' 'intentionally invalid host renderer' \
  > "${poison_home}/.local/lib/libwallpaper-engine-renderer.so"
doctor_output="$(
  HOME="${poison_home}" \
    XDG_CACHE_HOME="${poison_home}/.cache" \
    APPIMAGE_EXTRACT_AND_RUN=1 \
    "${output_appimage}" --cli doctor 2>&1 || true
)"
if ! grep -Fq 'OK renderer_symbols = loaded' <<<"${doctor_output}"; then
  printf 'AppImage failed to load its bundled renderer with a conflicting host installation:\n%s\n' \
    "${doctor_output}" >&2
  exit 1
fi
if grep -Fq "${poison_home}/.local/lib/libwallpaper-engine-renderer.so" <<<"${doctor_output}"; then
  printf 'AppImage selected a host renderer instead of its bundled renderer:\n%s\n' \
    "${doctor_output}" >&2
  exit 1
fi
rm -rf "${poison_home}"

printf '\nBuilt AppImage:\n%s\n' "${output_appimage}"
printf 'Size: %s\n' "$(du -h "${output_appimage}" | cut -f1)"
printf 'Renderer RUNPATH: %s\n' \
  "$(patchelf --print-rpath "${appdir}/usr/lib/libwallpaper-engine-renderer.so")"
printf 'CEF helper RUNPATH: %s\n' \
  "$(patchelf --print-rpath "${appdir}/usr/lib/we-cef-helper")"
