#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
common_dir="$(cd -- "${script_dir}/../common" && pwd)"
# shellcheck source=../common/versions.env
source "${common_dir}/versions.env"

prefix="${WE_LAYERD_APPIMAGE_GST_PREFIX:?WE_LAYERD_APPIMAGE_GST_PREFIX must be set}"
work_dir="${WE_LAYERD_APPIMAGE_GST_BUILD_ROOT:-${prefix}.build}"
jobs="${CMAKE_BUILD_PARALLEL_LEVEL:-$(nproc)}"
stamp_file="${prefix}/.we-layerd-gst-${APPIMAGE_GST_VERSION}-stamp"

if [[ -f "${stamp_file}" && \
      -f "${prefix}/lib/pkgconfig/gstreamer-va-1.0.pc" && \
      -f "${prefix}/lib/gstreamer-1.0/libgstva.so" && \
      -f "${prefix}/lib/gstreamer-1.0/libgstlibav.so" && \
      -f "${prefix}/lib/gstreamer-1.0/libgstvideobox.so" && \
      -f "${prefix}/lib/gstreamer-1.0/libgstvideocrop.so" && \
      -x "${prefix}/libexec/gstreamer-1.0/gst-plugin-scanner" ]]; then
  printf 'Using cached GStreamer %s prefix at %s\n' "${APPIMAGE_GST_VERSION}" "${prefix}"
  exit 0
fi

for command in meson ninja pkg-config tar; do
  if ! command -v "${command}" >/dev/null 2>&1; then
    printf 'Missing required command for GStreamer build: %s\n' "${command}" >&2
    exit 1
  fi
done

rm -rf "${prefix}" "${work_dir}"
mkdir -p "${prefix}" "${work_dir}"

export PKG_CONFIG_PATH="${prefix}/lib/pkgconfig${PKG_CONFIG_PATH:+:${PKG_CONFIG_PATH}}"
export LD_LIBRARY_PATH="${prefix}/lib${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
export PATH="${prefix}/bin:${PATH}"

build_component() {
  local name="$1"
  local archive="$2"
  shift 2

  local src_dir="${work_dir}/${name}-src"
  local build_dir="${work_dir}/${name}-build"
  mkdir -p "${src_dir}"
  tar -xJf "${WE_LAYERD_DOWNLOAD_CACHE}/${archive}" -C "${src_dir}" --strip-components=1

  meson setup "${build_dir}" "${src_dir}" \
    --prefix="${prefix}" \
    --libdir=lib \
    --libexecdir=libexec \
    --buildtype=release \
    --strip \
    -Dauto_features=disabled \
    -Dtests=disabled \
    -Ddoc=disabled \
    "$@"
  ninja -C "${build_dir}" -j "${jobs}"
  ninja -C "${build_dir}" install
}

build_component gstreamer "${APPIMAGE_GST_CORE_ARCHIVE}" \
  -Dtools=enabled \
  -Dcoretracers=disabled \
  -Dptp-helper-permissions=none

build_component gst-plugins-base "${APPIMAGE_GST_BASE_ARCHIVE}" \
  -Dalsa=enabled \
  -Dapp=enabled \
  -Daudioconvert=enabled \
  -Daudioresample=enabled \
  -Dgio=enabled \
  -Dplayback=enabled \
  -Dtypefind=enabled \
  -Dvideoconvertscale=enabled \
  -Dvolume=enabled \
  -Dorc=auto \
  -Dtools=disabled

build_component gst-plugins-good "${APPIMAGE_GST_GOOD_ARCHIVE}" \
  -Daudioparsers=enabled \
  -Dautodetect=enabled \
  -Ddeinterlace=enabled \
  -Disomp4=enabled \
  -Dpulse=enabled \
  -Dvideobox=enabled \
  -Dvideocrop=enabled \
  -Dvideofilter=enabled \
  -Dorc=auto

build_component gst-plugins-bad "${APPIMAGE_GST_BAD_ARCHIVE}" \
  -Dgpl=disabled \
  -Dva=enabled \
  -Dvideoparsers=enabled \
  -Dorc=auto

build_component gst-libav "${APPIMAGE_GST_LIBAV_ARCHIVE}"

rm -rf "${work_dir}"
printf '%s\n' "${APPIMAGE_GST_VERSION}" > "${stamp_file}"
printf 'Built GStreamer %s into %s\n' "${APPIMAGE_GST_VERSION}" "${prefix}"
