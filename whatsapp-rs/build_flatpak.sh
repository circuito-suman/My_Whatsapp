#!/usr/bin/env bash
# WhatsApp Desktop (Rust) - Flatpak Build & Packaging Script
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if ! command -v flatpak >/dev/null 2>&1 || ! command -v flatpak-builder >/dev/null 2>&1; then
    echo "Error: flatpak and flatpak-builder are required."
    exit 1
fi

flatpak install -y --noninteractive flathub \
    org.gnome.Platform//47 \
    org.gnome.Sdk//47 \
    org.freedesktop.Sdk.Extension.rust-stable//24.08 \
    org.freedesktop.Platform.ffmpeg-full//24.08

flatpak-builder --user --install --force-clean build-flatpak com.github.circuito.whatsapp.yaml
