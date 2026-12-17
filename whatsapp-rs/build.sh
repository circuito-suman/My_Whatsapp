#!/usr/bin/env bash
# WhatsApp Desktop (Rust) - Unified Build & AppImage Packaging Script
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TARGET_DIR="$SCRIPT_DIR/target/release"
BIN_PATH="$TARGET_DIR/whatsapp-desktop"

build_local() {
    echo "Building whatsapp-desktop (release)..."
    cargo build --manifest-path "$SCRIPT_DIR/Cargo.toml" --release --bin whatsapp-desktop
    ls -lh "$BIN_PATH"
}

build_appimage() {
    if [ ! -x "$BIN_PATH" ]; then
        build_local
    fi

    local work_dir="$SCRIPT_DIR/target/appimage"
    local appdir="$work_dir/WhatsApp-Desktop.AppDir"
    rm -rf "$appdir"
    mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/256x256/apps"

    cp "$BIN_PATH" "$appdir/usr/bin/whatsapp-desktop"
    cp "$SCRIPT_DIR/../resources/icons/whatsapp.png" "$appdir/whatsapp-desktop.png"
    cp "$SCRIPT_DIR/../resources/icons/whatsapp.png" "$appdir/usr/share/icons/hicolor/256x256/apps/whatsapp-desktop.png"

    cat > "$appdir/whatsapp-desktop.desktop" << 'EOD'
[Desktop Entry]
Name=WhatsApp Desktop
Comment=Fast, native Linux WhatsApp Desktop client (Rust + WebKitGTK)
Exec=whatsapp-desktop
Icon=whatsapp-desktop
Type=Application
Categories=Network;InstantMessaging;Chat;
StartupNotify=true
EOD
    cp "$appdir/whatsapp-desktop.desktop" "$appdir/usr/share/applications/whatsapp-desktop.desktop"

    if [ ! -x "$work_dir/linuxdeploy-x86_64.AppImage" ]; then
        curl -fsSL --connect-timeout 10 -m 60 \
            "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage" \
            -o "$work_dir/linuxdeploy-x86_64.AppImage"
        chmod +x "$work_dir/linuxdeploy-x86_64.AppImage"
    fi

    "$work_dir/linuxdeploy-x86_64.AppImage" \
        --appdir "$appdir" \
        --executable "$appdir/usr/bin/whatsapp-desktop" \
        --desktop-file "$appdir/whatsapp-desktop.desktop" \
        --icon-file "$appdir/whatsapp-desktop.png" \
        --output appimage
}

case "${1:-help}" in
    local)
        build_local
        ;;
    appimage)
        build_appimage
        ;;
    flatpak)
        exec "$SCRIPT_DIR/build_flatpak.sh"
        ;;
    clean)
        cargo clean --manifest-path "$SCRIPT_DIR/Cargo.toml"
        ;;
    *)
        echo "Usage: $0 {local|appimage|flatpak|clean}"
        exit 1
        ;;
esac
