#!/usr/bin/env bash
set -euo pipefail

plugin_so="${1:?usage: check_public_abi.sh <path/to/libwe_plasma_plugin.so>}"

if [[ ! -f "${plugin_so}" ]]; then
    printf 'Plugin binary not found: %s\n' "${plugin_so}" >&2
    exit 1
fi

if readelf -V "${plugin_so}" | grep -q "PRIVATE_API"; then
    printf 'ERROR: %s depends on Qt private ABI symbols!\n' "${plugin_so}" >&2
    readelf -V "${plugin_so}" | grep "PRIVATE_API" >&2
    exit 1
fi

needed="$(readelf -d "${plugin_so}" | awk '/\(NEEDED\)/ { print $NF }')"
if printf '%s\n' "${needed}" | grep -Eq 'libPlasma|libKF6|libKWayland|libQt6.*Private'; then
    printf 'ERROR: %s links forbidden Plasma/KF6/Private libraries:\n%s\n' "${plugin_so}" "${needed}" >&2
    exit 1
fi

printf 'OK: %s uses strictly public Qt6 ABI (no Qt_6_PRIVATE_API, no libPlasma/KF6)\n' "${plugin_so}"
printf 'DT_NEEDED:\n%s\n' "${needed}"
