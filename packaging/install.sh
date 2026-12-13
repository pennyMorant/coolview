#!/usr/bin/env sh
# Coolview one-line Linux installer
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/pennyMorant/coolview/main/packaging/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/pennyMorant/coolview/main/packaging/install.sh | sh -s -- --release
set -eu

REPO="pennyMorant/coolview"
CHANNEL="preview"

for arg in "$@"; do
  case "$arg" in
    --release|--stable) CHANNEL="release" ;;
    --preview) CHANNEL="preview" ;;
    --help|-h)
      echo "Usage: install.sh [--preview | --release]"
      exit 0
      ;;
  esac
done

ARCH="$(uname -m)"
if [ "$ARCH" != "x86_64" ] && [ "$ARCH" != "amd64" ]; then
  echo "Error: Coolview prebuilt binaries currently target x86_64 (detected: $ARCH)." >&2
  echo "Please build from source: https://github.com/$REPO#build-from-source" >&2
  exit 1
fi

if ! command -v curl >/dev/null 2>&1; then
  echo "Error: curl is required to download Coolview." >&2
  exit 1
fi

if [ "$CHANNEL" = "release" ]; then
  BASE_URL="https://github.com/$REPO/releases/latest/download"
  API_URL="https://api.github.com/repos/$REPO/releases/latest"
  TAG="$(curl -fsSL "$API_URL" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)"
  if [ -z "$TAG" ]; then
    echo "No stable release found yet; falling back to preview channel..."
    CHANNEL="preview"
    BASE_URL="https://github.com/$REPO/releases/download/preview"
    VER="preview"
  else
    VER="${TAG#v}"
  fi
else
  BASE_URL="https://github.com/$REPO/releases/download/preview"
  VER="preview"
fi

refresh_system_caches() {
  if command -v update-desktop-database >/dev/null 2>&1; then
    sudo update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    sudo gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
  fi
}

install_appimage() {
  APP_DIR="$HOME/Applications"
  BIN_DIR="$HOME/.local/bin"
  APPIMAGE_PATH="$APP_DIR/Coolview.AppImage"
  ASSET_URL="$BASE_URL/Coolview-${VER}-x86_64.AppImage"

  mkdir -p "$APP_DIR" "$BIN_DIR"
  echo "Downloading Coolview AppImage ($CHANNEL) -> $APPIMAGE_PATH"
  curl -fL --progress-bar -o "${APPIMAGE_PATH}.tmp" "$ASSET_URL"
  chmod +x "${APPIMAGE_PATH}.tmp"
  mv -f "${APPIMAGE_PATH}.tmp" "$APPIMAGE_PATH"

  ln -sf "$APPIMAGE_PATH" "$BIN_DIR/coolview"
  echo "Creating desktop launcher & icons..."
  "$APPIMAGE_PATH" --install-desktop || true
  echo "Done! Launch Coolview from your application menu or run 'coolview'."
}

if command -v apt-get >/dev/null 2>&1 && command -v dpkg >/dev/null 2>&1; then
  TMP_DEB="/tmp/coolview_${VER}_amd64.deb"
  ASSET_URL="$BASE_URL/coolview_${VER}_amd64.deb"
  echo "Downloading native Debian/Ubuntu package ($CHANNEL)..."
  curl -fL --progress-bar -o "$TMP_DEB" "$ASSET_URL"
  chmod 0644 "$TMP_DEB"
  sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y "$TMP_DEB"
  rm -f "$TMP_DEB"
  refresh_system_caches
  echo "Done! Coolview and its desktop launcher are installed."
elif command -v dnf >/dev/null 2>&1; then
  TMP_RPM="/tmp/coolview-${VER}.x86_64.rpm"
  ASSET_URL="$BASE_URL/coolview-${VER}.x86_64.rpm"
  echo "Downloading native Fedora/RHEL package ($CHANNEL)..."
  curl -fL --progress-bar -o "$TMP_RPM" "$ASSET_URL"
  chmod 0644 "$TMP_RPM"
  sudo dnf install -y "$TMP_RPM"
  rm -f "$TMP_RPM"
  refresh_system_caches
  echo "Done! Coolview and its desktop launcher are installed."
elif command -v zypper >/dev/null 2>&1; then
  TMP_RPM="/tmp/coolview-${VER}.x86_64.rpm"
  ASSET_URL="$BASE_URL/coolview-${VER}.x86_64.rpm"
  echo "Downloading native openSUSE package ($CHANNEL)..."
  curl -fL --progress-bar -o "$TMP_RPM" "$ASSET_URL"
  chmod 0644 "$TMP_RPM"
  sudo zypper --non-interactive install --allow-unsigned-rpm "$TMP_RPM"
  rm -f "$TMP_RPM"
  refresh_system_caches
  echo "Done! Coolview and its desktop launcher are installed."
else
  install_appimage
fi
