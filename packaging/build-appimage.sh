#!/usr/bin/env bash
# Package Coolview release binary + desktop metadata into Coolview-${ARCH}.AppImage (x86_64 or aarch64).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

RAW_ARCH="${ARCH:-$(uname -m)}"
case "${RAW_ARCH}" in
    x86_64|amd64)
        ARCH="x86_64"
        ;;
    aarch64|arm64)
        ARCH="aarch64"
        ;;
    *)
        echo "Error: Unsupported AppImage architecture '${RAW_ARCH}'. Expected 'x86_64' or 'aarch64'." >&2
        exit 1
        ;;
esac

BINARY_PATH="${BINARY_PATH:-${REPO_ROOT}/target/release/coolview}"
DESKTOP_PATH="${REPO_ROOT}/packaging/coolview.desktop"
ICON_PATH="${REPO_ROOT}/packaging/coolview.svg"
ICON_DIR="${REPO_ROOT}/packaging/icons"
BUILD_DIR="${BUILD_DIR:-${REPO_ROOT}/target/appimage}"
APPDIR="${BUILD_DIR}/Coolview-${ARCH}.AppDir"
OUTPUT_APPIMAGE="${OUTPUT_APPIMAGE:-${REPO_ROOT}/Coolview-${ARCH}.AppImage}"

if [[ ! -x "${BINARY_PATH}" ]]; then
    echo "Error: Release binary not found or not executable at '${BINARY_PATH}'." >&2
    echo "Build it first with: cargo build --release" >&2
    exit 1
fi

for required_file in "${DESKTOP_PATH}" "${ICON_PATH}" "${ICON_DIR}/coolview-256.png"; do
    if [[ ! -f "${required_file}" ]]; then
        echo "Error: Required packaging asset missing: '${required_file}'" >&2
        exit 1
    fi
done

APPIMAGETOOL_BIN="${APPIMAGETOOL:-}"
if [[ -z "${APPIMAGETOOL_BIN}" ]]; then
    if command -v appimagetool >/dev/null 2>&1; then
        APPIMAGETOOL_BIN="$(command -v appimagetool)"
    elif [[ -x "${BUILD_DIR}/appimagetool-${ARCH}.AppImage" ]]; then
        APPIMAGETOOL_BIN="${BUILD_DIR}/appimagetool-${ARCH}.AppImage"
    else
        mkdir -p "${BUILD_DIR}"
        APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage"
        echo "Downloading appimagetool from ${APPIMAGETOOL_URL} ..."
        curl -fsSL "${APPIMAGETOOL_URL}" -o "${BUILD_DIR}/appimagetool-${ARCH}.AppImage"
        chmod +x "${BUILD_DIR}/appimagetool-${ARCH}.AppImage"
        APPIMAGETOOL_BIN="${BUILD_DIR}/appimagetool-${ARCH}.AppImage"
    fi
fi

echo "Assembling AppDir at ${APPDIR} ..."
rm -rf "${APPDIR}"
mkdir -p \
    "${APPDIR}/usr/bin" \
    "${APPDIR}/usr/share/applications" \
    "${APPDIR}/usr/share/icons/hicolor/scalable/apps" \
    "${APPDIR}/usr/share/icons/hicolor/64x64/apps" \
    "${APPDIR}/usr/share/icons/hicolor/128x128/apps" \
    "${APPDIR}/usr/share/icons/hicolor/256x256/apps" \
    "${APPDIR}/usr/share/icons/hicolor/512x512/apps" \
    "${APPDIR}/usr/share/pixmaps" \
    "${APPDIR}/usr/share/licenses/coolview"

install -Dm755 "${BINARY_PATH}" "${APPDIR}/usr/bin/coolview"
install -Dm644 "${DESKTOP_PATH}" "${APPDIR}/usr/share/applications/coolview.desktop"
install -Dm644 "${ICON_PATH}" "${APPDIR}/usr/share/icons/hicolor/scalable/apps/coolview.svg"
install -Dm644 "${ICON_DIR}/coolview-64.png" "${APPDIR}/usr/share/icons/hicolor/64x64/apps/coolview.png"
install -Dm644 "${ICON_DIR}/coolview-128.png" "${APPDIR}/usr/share/icons/hicolor/128x128/apps/coolview.png"
install -Dm644 "${ICON_DIR}/coolview-256.png" "${APPDIR}/usr/share/icons/hicolor/256x256/apps/coolview.png"
install -Dm644 "${ICON_DIR}/coolview-512.png" "${APPDIR}/usr/share/icons/hicolor/512x512/apps/coolview.png"
install -Dm644 "${ICON_DIR}/coolview-256.png" "${APPDIR}/usr/share/pixmaps/coolview.png"

if [[ -f "${REPO_ROOT}/LICENSE-MIT" ]]; then
    install -Dm644 "${REPO_ROOT}/LICENSE-MIT" "${APPDIR}/usr/share/licenses/coolview/LICENSE-MIT"
fi
if [[ -f "${REPO_ROOT}/LICENSE-APACHE" ]]; then
    install -Dm644 "${REPO_ROOT}/LICENSE-APACHE" "${APPDIR}/usr/share/licenses/coolview/LICENSE-APACHE"
fi

# Root AppDir entrypoints expected by AppImage runtime & file manager thumbnailers
cp "${DESKTOP_PATH}" "${APPDIR}/coolview.desktop"
cp "${ICON_PATH}" "${APPDIR}/coolview.svg"
cp "${ICON_DIR}/coolview-256.png" "${APPDIR}/coolview.png"
ln -sf "coolview.png" "${APPDIR}/.DirIcon"

cat > "${APPDIR}/AppRun" <<'EOF'
#!/bin/sh
set -e
HERE="$(dirname "$(readlink -f "${0}")")"
export PATH="${HERE}/usr/bin:${PATH}"
export XDG_DATA_DIRS="${HERE}/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "${HERE}/usr/bin/coolview" "$@"
EOF
chmod 0755 "${APPDIR}/AppRun"

# Allow running appimagetool inside Docker / GitHub Actions runners without FUSE2
export ARCH
export APPIMAGE_EXTRACT_AND_RUN="${APPIMAGE_EXTRACT_AND_RUN:-1}"

echo "Building ${OUTPUT_APPIMAGE} ..."
"${APPIMAGETOOL_BIN}" --no-appstream "${APPDIR}" "${OUTPUT_APPIMAGE}"
chmod +x "${OUTPUT_APPIMAGE}"

echo "Successfully built: ${OUTPUT_APPIMAGE}"
