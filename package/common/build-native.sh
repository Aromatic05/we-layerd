#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/../.." && pwd)"
renderer_root="${repo_root}/third_party/wallpaper-engine-renderer"
build_root="${WE_LAYERD_NATIVE_BUILD_ROOT:-${repo_root}/target/we-renderer-upstream/build}"
install_root="${WE_LAYERD_NATIVE_INSTALL_ROOT:-${repo_root}/target/we-renderer-upstream/install}"

for command in cmake strip; do
  if ! command -v "${command}" >/dev/null 2>&1; then
    printf 'Missing required command: %s\n' "${command}" >&2
    exit 1
  fi
done

if [[ ! -f "${renderer_root}/CMakeLists.txt" ]]; then
  printf 'Renderer submodule is missing at %s\n' "${renderer_root}" >&2
  exit 1
fi

if [[ -f "${install_root}/lib/libwallpaper-engine-renderer.so" && \
      -f "${install_root}/lib/we-cef-helper" && \
      "${WE_LAYERD_REUSE_NATIVE_INSTALL:-0}" == 1 ]]; then
  printf 'Using cached native renderer install at %s\n' "${install_root}"
  exit 0
fi

if [[ -n "${WE_LAYERD_APPIMAGE_GST_PREFIX:-}" ]]; then
  export PKG_CONFIG_PATH="${WE_LAYERD_APPIMAGE_GST_PREFIX}/lib/pkgconfig${PKG_CONFIG_PATH:+:${PKG_CONFIG_PATH}}"
  export LIBRARY_PATH="${WE_LAYERD_APPIMAGE_GST_PREFIX}/lib${LIBRARY_PATH:+:${LIBRARY_PATH}}"
  export LD_LIBRARY_PATH="${WE_LAYERD_APPIMAGE_GST_PREFIX}/lib${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
fi

cmake_args=(
  -S "${renderer_root}"
  -B "${build_root}"
  -DCMAKE_BUILD_TYPE=Release
  -DCMAKE_INSTALL_PREFIX="${install_root}"
  -DCMAKE_INSTALL_LIBDIR=lib
  -DBUILD_WEWEB=ON
  -DBUILD_TESTING=OFF
)
if [[ -z "${CMAKE_GENERATOR:-}" ]] && command -v ninja >/dev/null 2>&1; then
  if [[ -f "${build_root}/CMakeCache.txt" ]] && \
     ! grep -qx 'CMAKE_GENERATOR:INTERNAL=Ninja' "${build_root}/CMakeCache.txt"; then
    rm -rf "${build_root}"
  fi
  cmake_args=(-G Ninja "${cmake_args[@]}")
fi
if [[ -n "${CMAKE_C_COMPILER_LAUNCHER:-}" ]]; then
  cmake_args+=("-DCMAKE_C_COMPILER_LAUNCHER=${CMAKE_C_COMPILER_LAUNCHER}")
elif command -v sccache >/dev/null 2>&1; then
  cmake_args+=("-DCMAKE_C_COMPILER_LAUNCHER=sccache")
elif command -v ccache >/dev/null 2>&1; then
  cmake_args+=("-DCMAKE_C_COMPILER_LAUNCHER=ccache")
fi
if [[ -n "${CMAKE_CXX_COMPILER_LAUNCHER:-}" ]]; then
  cmake_args+=("-DCMAKE_CXX_COMPILER_LAUNCHER=${CMAKE_CXX_COMPILER_LAUNCHER}")
elif command -v sccache >/dev/null 2>&1; then
  cmake_args+=("-DCMAKE_CXX_COMPILER_LAUNCHER=sccache")
elif command -v ccache >/dev/null 2>&1; then
  cmake_args+=("-DCMAKE_CXX_COMPILER_LAUNCHER=ccache")
fi
probe_linker() {
  local flag="$1"
  local probe_dir
  probe_dir="$(mktemp -d)"
  printf 'int main() { return 0; }\n' > "${probe_dir}/probe.cpp"
  if "${CXX:-c++}" "${probe_dir}/probe.cpp" "${flag}" -o "${probe_dir}/probe" >/dev/null 2>&1; then
    rm -rf "${probe_dir}"
    return 0
  fi
  rm -rf "${probe_dir}"
  return 1
}
if command -v mold >/dev/null 2>&1 && probe_linker -fuse-ld=mold; then
  cmake_args+=("-DCMAKE_EXE_LINKER_FLAGS=-fuse-ld=mold" "-DCMAKE_SHARED_LINKER_FLAGS=-fuse-ld=mold")
elif command -v ld.lld >/dev/null 2>&1 && probe_linker -fuse-ld=lld; then
  cmake_args+=("-DCMAKE_EXE_LINKER_FLAGS=-fuse-ld=lld" "-DCMAKE_SHARED_LINKER_FLAGS=-fuse-ld=lld")
fi
cmake "${cmake_args[@]}"

parallel_jobs="${CMAKE_BUILD_PARALLEL_LEVEL:-$(nproc 2>/dev/null || echo 1)}"
cmake --build "${build_root}" \
  --target wallpaper-engine-renderer we-cef-helper \
  --parallel "${parallel_jobs}"
cmake --install "${build_root}"

for artifact in \
  "${install_root}/lib/libwallpaper-engine-renderer.so" \
  "${install_root}/lib/we-cef-helper"; do
  if [[ ! -f "${artifact}" ]]; then
    printf 'Native build did not produce %s\n' "${artifact}" >&2
    exit 1
  fi
  strip --strip-unneeded "${artifact}"
done
