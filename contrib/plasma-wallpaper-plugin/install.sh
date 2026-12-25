#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
build_dir="${WE_PLASMA_BUILD_DIR:-${script_dir}/build}"
install_root="${XDG_DATA_HOME:-${HOME}/.local/share}/plasma/wallpapers/io.github.weLayerd.plasma"

cmake -S "${script_dir}" -B "${build_dir}" \
    -DCMAKE_BUILD_TYPE=Release \
    -DWE_PLASMA_BUILD_TESTS=ON
cmake --build "${build_dir}" --parallel "$(nproc)"
ctest --test-dir "${build_dir}" --output-on-failure

mkdir -p "$(dirname -- "${install_root}")"
rm -rf "${install_root}"
cp -a "${build_dir}/staged/io.github.weLayerd.plasma" "${install_root}"

printf 'Installed Plasma 6 wallpaper plugin to %s\n' "${install_root}"
printf 'Select "we-layerd" in Desktop & Wallpaper settings, and set backend = "plasma" in ~/.config/we-layerd/config.toml.\n'
