#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT_DIR="${ROOT_DIR}/package/macos/out"
APP_NAME="WE Layerd.app"
APP_DIR="${OUT_DIR}/${APP_NAME}"
PROFILE="release"
MAKE_DMG=0
SKIP_BUILD=0

usage() {
    cat <<'EOF'
Usage: package/macos/build.sh [--release|--debug] [--dmg] [--skip-build]

Builds a self-contained, zero-external-dependency macOS .app bundle
(Contents/MacOS/{we-gui,we-layerd,we-workshop-helper} + Contents/Frameworks/{renderer,Vulkan,MoltenVK,DXC,lz4}
+ Contents/Resources/vulkan/icd.d/MoltenVK_icd.json).
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --release) PROFILE="release"; shift ;;
        --debug) PROFILE="debug"; shift ;;
        --dmg) MAKE_DMG=1; shift ;;
        --skip-build) SKIP_BUILD=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 1 ;;
    esac
done

ARCH="$(uname -m)"
VERSION="$(sed -nE 's/^version = "([^"]+)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)"
VERSION="${VERSION:-0.0.0}"

VULKAN_SDK_LIB="${VULKAN_SDK_LIB:-${ROOT_DIR}/.deps/vulkan-sdk/macOS/lib}"
RENDERER_BUILD_DIR="${RENDERER_BUILD_DIR:-${ROOT_DIR}/target/macos-renderer-build}"
RENDERER_DYLIB="${RENDERER_BUILD_DIR}/src/libwallpaper-engine-renderer.dylib"

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    echo "==> Building wallpaper-engine-renderer (${ARCH})..."
    if [[ -d "${RENDERER_BUILD_DIR}" ]]; then
        cmake --build "${RENDERER_BUILD_DIR}" --target wallpaper-engine-renderer --parallel "$(sysctl -n hw.ncpu)"
    else
        echo "ERROR: ${RENDERER_BUILD_DIR} not found. Configure CMake for macOS renderer first." >&2
        exit 1
    fi

    echo "==> Building we-layerd, we-gui, and we-workshop-helper (${PROFILE})..."
    if [[ "${PROFILE}" == "release" ]]; then
        cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --release -p we-layerd -p we-gui -p we-workshop
    else
        cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" -p we-layerd -p we-gui -p we-workshop
    fi
fi

BIN_DIR="${ROOT_DIR}/target/${PROFILE}"
for f in "${BIN_DIR}/we-gui" "${BIN_DIR}/we-layerd" "${BIN_DIR}/we-workshop-helper" "${RENDERER_DYLIB}"; do
    if [[ ! -f "${f}" ]]; then
        echo "ERROR: Required build artifact missing: ${f}" >&2
        exit 1
    fi
done

find_dylib() {
    local name="$1"
    shift
    for candidate in "$@"; do
        if [[ -f "${candidate}" ]]; then
            echo "${candidate}"
            return 0
        fi
    done
    echo "ERROR: Could not locate ${name} in search paths" >&2
    return 1
}

LIB_VULKAN="$(find_dylib libvulkan.1.dylib \
    "${VULKAN_SDK_LIB}/libvulkan.1.dylib" \
    "/opt/homebrew/opt/vulkan-loader/lib/libvulkan.1.dylib" \
    "/usr/local/opt/vulkan-loader/lib/libvulkan.1.dylib")"
LIB_MOLTENVK="$(find_dylib libMoltenVK.dylib \
    "${VULKAN_SDK_LIB}/libMoltenVK.dylib" \
    "/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib" \
    "/usr/local/opt/molten-vk/lib/libMoltenVK.dylib")"
LIB_DXC="$(find_dylib libdxcompiler.dylib \
    "${VULKAN_SDK_LIB}/libdxcompiler.dylib" \
    "/opt/homebrew/lib/libdxcompiler.dylib")"
LIB_LZ4="$(find_dylib liblz4.1.dylib \
    "/opt/homebrew/opt/lz4/lib/liblz4.1.dylib" \
    "/usr/local/opt/lz4/lib/liblz4.1.dylib" \
    "${VULKAN_SDK_LIB}/liblz4.1.dylib")"

echo "==> Staging ${APP_DIR}..."
rm -rf "${APP_DIR}"
mkdir -p \
    "${APP_DIR}/Contents/MacOS" \
    "${APP_DIR}/Contents/Frameworks" \
    "${APP_DIR}/Contents/Resources/vulkan/icd.d"

cp "${BIN_DIR}/we-gui" "${APP_DIR}/Contents/MacOS/we-gui"
cp "${BIN_DIR}/we-layerd" "${APP_DIR}/Contents/MacOS/we-layerd"
cp "${BIN_DIR}/we-workshop-helper" "${APP_DIR}/Contents/MacOS/we-workshop-helper"
chmod 755 "${APP_DIR}/Contents/MacOS/we-gui" "${APP_DIR}/Contents/MacOS/we-layerd" "${APP_DIR}/Contents/MacOS/we-workshop-helper"

copy_thin_dylib() {
    local src="$1"
    local dst="$2"
    if lipo -info "${src}" 2>/dev/null | grep -q "Architectures in the fat file"; then
        lipo -thin "${ARCH}" "${src}" -output "${dst}"
    else
        cp -L "${src}" "${dst}"
    fi
    chmod 755 "${dst}"
}

copy_thin_dylib "${RENDERER_DYLIB}" "${APP_DIR}/Contents/Frameworks/libwallpaper-engine-renderer.dylib"
copy_thin_dylib "${LIB_VULKAN}" "${APP_DIR}/Contents/Frameworks/libvulkan.1.dylib"
copy_thin_dylib "${LIB_MOLTENVK}" "${APP_DIR}/Contents/Frameworks/libMoltenVK.dylib"
copy_thin_dylib "${LIB_DXC}" "${APP_DIR}/Contents/Frameworks/libdxcompiler.dylib"
copy_thin_dylib "${LIB_LZ4}" "${APP_DIR}/Contents/Frameworks/liblz4.1.dylib"

echo "==> Rewriting Mach-O install names & rpaths..."
for dylib in "${APP_DIR}/Contents/Frameworks/"*.dylib; do
    base="$(basename "${dylib}")"
    install_name_tool -id "@rpath/${base}" "${dylib}"
    # Strip any absolute build-machine rpaths
    while IFS= read -r rp; do
        [[ -z "${rp}" ]] && continue
        install_name_tool -delete_rpath "${rp}" "${dylib}" 2>/dev/null || true
    done < <(otool -l "${dylib}" | awk '/cmd LC_RPATH/{f=1;next} f && /path /{print $2; f=0}')
    install_name_tool -add_rpath "@loader_path" "${dylib}" 2>/dev/null || true

    # Rewrite non-system dylib references to @rpath/<basename>
    while IFS= read -r dep; do
        [[ -z "${dep}" ]] && continue
        case "${dep}" in
            /System/*|/usr/lib/*|@rpath/*|@loader_path/*|@executable_path/*) ;;
            *)
                dep_base="$(basename "${dep}")"
                install_name_tool -change "${dep}" "@rpath/${dep_base}" "${dylib}"
                ;;
        esac
    done < <(otool -L "${dylib}" | tail -n +2 | awk '{print $1}')
done

cat > "${APP_DIR}/Contents/Resources/vulkan/icd.d/MoltenVK_icd.json" <<'EOF'
{
    "file_format_version": "1.0.0",
    "ICD": {
        "library_path": "../../../Frameworks/libMoltenVK.dylib",
        "api_version": "1.4.0",
        "is_portability_driver": true
    }
}
EOF

sed "s/@VERSION@/${VERSION}/g" "${ROOT_DIR}/package/macos/Info.plist.in" > "${APP_DIR}/Contents/Info.plist"

# Generate AppIcon.icns deterministically from the pre-rendered 1024px PNG
# (avoids headless CI failures with qlmanage) with qlmanage fallback.
LOGO_PNG="${ROOT_DIR}/apps/we-gui/assets/we-gui-logo-1024.png"
SVG_LOGO="${ROOT_DIR}/apps/we-gui/assets/we-gui-logo.svg"
ICON_TMP="$(mktemp -d)"
BASE_PNG=""
if [[ -f "${LOGO_PNG}" ]]; then
    BASE_PNG="${LOGO_PNG}"
elif [[ -f "${SVG_LOGO}" ]] && command -v qlmanage >/dev/null 2>&1; then
    if qlmanage -t -s 1024 -o "${ICON_TMP}" "${SVG_LOGO}" >/dev/null 2>&1; then
        candidate="${ICON_TMP}/$(basename "${SVG_LOGO}").png"
        if [[ -f "${candidate}" ]]; then
            BASE_PNG="${candidate}"
        fi
    fi
fi

if [[ -z "${BASE_PNG}" ]]; then
    rm -rf "${ICON_TMP}"
    echo "ERROR: Missing icon source (${LOGO_PNG} / ${SVG_LOGO})" >&2
    exit 1
fi

ICONSET="${ICON_TMP}/AppIcon.iconset"
mkdir -p "${ICONSET}"
for sz in 16 32 128 256 512; do
    sips -z "${sz}" "${sz}" "${BASE_PNG}" --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "${sz2}" "${sz2}" "${BASE_PNG}" --out "${ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"
rm -rf "${ICON_TMP}"
if [[ ! -s "${APP_DIR}/Contents/Resources/AppIcon.icns" ]]; then
    echo "ERROR: Failed to generate ${APP_DIR}/Contents/Resources/AppIcon.icns" >&2
    exit 1
fi

echo "==> Ad-hoc code signing bundle..."
for dylib in "${APP_DIR}/Contents/Frameworks/"*.dylib; do
    codesign --force --sign - "${dylib}"
done
codesign --force --sign - "${APP_DIR}/Contents/MacOS/we-layerd"
codesign --force --sign - "${APP_DIR}/Contents/MacOS/we-workshop-helper"
codesign --force --sign - "${APP_DIR}/Contents/MacOS/we-gui"
codesign --force --sign - "${APP_DIR}"

echo "==> Auditing dynamic library dependencies (zero-external-dependency check)..."
AUDIT_FAIL=0
for bin in "${APP_DIR}/Contents/MacOS/"* "${APP_DIR}/Contents/Frameworks/"*.dylib; do
    while IFS= read -r dep; do
        [[ -z "${dep}" ]] && continue
        case "${dep}" in
            /System/Library/*|/usr/lib/*|@rpath/*|@loader_path/*|@executable_path/*) ;;
            *)
                echo "FAIL: External dependency in ${bin}: ${dep}" >&2
                AUDIT_FAIL=1
                ;;
        esac
    done < <(otool -L "${bin}" | tail -n +2 | awk '{print $1}')
done
if [[ "${AUDIT_FAIL}" -ne 0 ]]; then
    echo "ERROR: Bundle failed zero-external-dependency audit!" >&2
    exit 1
fi

echo "==> Bundle size:"
du -sh "${APP_DIR}"
ls -lh "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Frameworks"

if [[ "${MAKE_DMG}" -eq 1 ]]; then
    DMG_PATH="${OUT_DIR}/we-layerd-${VERSION}-macos-${ARCH}.dmg"
    DMG_STAGE="$(mktemp -d)"
    cp -R "${APP_DIR}" "${DMG_STAGE}/"
    ln -s /Applications "${DMG_STAGE}/Applications"
    rm -f "${DMG_PATH}"
    echo "==> Creating DMG at ${DMG_PATH}..."
    hdiutil create -volname "WE Layerd ${VERSION}" -srcfolder "${DMG_STAGE}" -ov -format UDZO "${DMG_PATH}" >/dev/null
    rm -rf "${DMG_STAGE}"
    ls -lh "${DMG_PATH}"
fi

echo "==> Done: ${APP_DIR}"
