#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/../.." && pwd)"
common_dir="${repo_root}/package/common"
out_dir="${script_dir}/out"
work_dir="${out_dir}/work"
vendor_dir="${out_dir}/vendor"
version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "${repo_root}/Cargo.toml" | head -n1)"

for command in cargo curl dpkg-buildpackage sha256sum tar; do
  if ! command -v "${command}" >/dev/null 2>&1; then
    printf 'Missing required command: %s\n' "${command}" >&2
    exit 1
  fi
done

prebuilt_root="${WE_LAYERD_PREBUILT_ROOT:-}"
if [[ -n "${prebuilt_root}" ]]; then
  prebuilt_files=(
    "${prebuilt_root}/bin/we-layerd"
    "${prebuilt_root}/bin/we-gui"
    "${prebuilt_root}/bin/we-workshop-helper"
    "${prebuilt_root}/lib/libwallpaper-engine-renderer.so"
    "${prebuilt_root}/lib/we-cef-helper"
  )
  for artifact in "${prebuilt_files[@]}"; do
    if [[ ! -f "${artifact}" ]]; then
      printf 'Missing prebuilt release artifact: %s\n' "${artifact}" >&2
      exit 1
    fi
  done

  # GitHub artifact transport does not preserve executable mode bits.
  chmod 0755 \
    "${prebuilt_root}/bin/we-layerd" \
    "${prebuilt_root}/bin/we-gui" \
    "${prebuilt_root}/bin/we-workshop-helper" \
    "${prebuilt_root}/lib/we-cef-helper"
fi

# shellcheck source=../common/versions.env
source "${common_dir}/versions.env"
"${common_dir}/fetch-dependencies.sh" all

rm -rf "${out_dir}"
mkdir -p "${work_dir}" "${vendor_dir}/cef" "${vendor_dir}/dxc"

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
  orig_archive="${work_dir}/we-layerd_${version}.orig.tar.xz"
  cp -f "${source_archive}" "${orig_archive}"
  tar -xJf "${source_archive}" -C "${work_dir}"
fi
cp -a "${script_dir}/debian" "${source_dir}/debian"
chmod 0755 "${source_dir}/debian/rules"

tar -xjf "${WE_LAYERD_DOWNLOAD_CACHE}/${CEF_ARCHIVE}" \
  -C "${vendor_dir}/cef" --strip-components=1
tar -xzf "${WE_LAYERD_DOWNLOAD_CACHE}/${DXC_ARCHIVE}" \
  -C "${vendor_dir}/dxc"

export CEF_ROOT="${vendor_dir}/cef"
export DXC_ROOT="${vendor_dir}/dxc"
export CMAKE_PREFIX_PATH="${DXC_ROOT}"
export PATH="${DXC_ROOT}/bin:${PATH}"

(
  cd "${source_dir}"
  dpkg_build_args=(--build=binary --no-sign)
  if [[ -n "${WE_LAYERD_PREBUILT_ROOT:-}" ]]; then
    dpkg_build_args+=(--no-check-builddeps)
  fi
  dpkg-buildpackage "${dpkg_build_args[@]}"
)

find "${work_dir}" -maxdepth 1 -type f \
  \( -name '*.deb' -o -name '*.ddeb' -o -name '*.buildinfo' -o -name '*.changes' \) \
  -exec mv -f {} "${out_dir}/" \;

printf '\nBuilt Ubuntu packages:\n'
find "${out_dir}" -maxdepth 1 -type f \
  \( -name '*.deb' -o -name '*.ddeb' \) -print | sort
