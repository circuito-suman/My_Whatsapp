# WhatsApp Desktop for Linux (`whatsapp-rs`)

Native Linux WhatsApp Desktop client ported from C++20 / Qt 6.8 WebEngine (`My_Whatsapp`) to **Rust** (`wry` + `tao` + `WebKitGTK 4.1`, `zbus`, `ashpd`, `tiny-skia`, `tray-icon`, `mimalloc`).

## Workspace Layout

```text
whatsapp-rs/
├── Cargo.toml                 # Workspace & release profile (LTO, opt-level="z", strip)
├── deny.toml                  # cargo-deny policy (advisories, licenses, bans, sources)
├── DECISIONS.md               # Architectural decision log
├── PARITY.md                  # 1:1 feature parity checklist
├── SECURITY.md                # Security audit, fuzzing, and attack-surface review
├── build.sh                   # Local release + AppImage packaging script
├── build_flatpak.sh           # Flatpak build helper (GNOME 47 / WebKitGTK runtime)
├── com.github.circuito.whatsapp.yaml
├── crates/
│   ├── core/                  # Domain logic, host whitelist, sanitizer, CSV CWE-1236, TOML settings
│   ├── ipc/                   # Single-instance Unix socket + SO_PEERCRED verification
│   ├── tray/                  # Antialiased unread badge renderer (tiny-skia) + StatusNotifierItem
│   ├── mpris/                 # MPRIS2 DBus service (org.mpris.MediaPlayer2.whatsapp) via zbus
│   ├── portal-share/          # ScreenCast (PipeWire), ColorScheme sync, Desktop Notifications
│   └── webview-shell/         # GTK3 + WebKitGTK (wry/tao) desktop shell & binary (`whatsapp-desktop`)
├── tests/                     # 17 ported tests + 6 Section 6.4 security tests
└── fuzz/                      # cargo-fuzz targets for filename and CSV sanitizers
```

## Architecture Differences vs C++20/Qt6

- **Webview engine**: `wry` on Linux uses **WebKitGTK 4.1** (`libwebkit2gtk-4.1`) instead of Chromium/QtWebEngine. See [DECISIONS.md](DECISIONS.md) for how memory footprint (`CacheModel::DocumentBrowser`, `mimalloc` page collection) and WebRTC LAN candidate filtering are adapted.
- **Pure-Rust Linux desktop primitives**: `zbus` replaces `Qt6::DBus` for MPRIS2 and Freedesktop Notifications; `ashpd` handles `xdg-desktop-portal` ScreenCast + ColorScheme theme auto-sync; `tray-icon` (`ksni`) + `tiny-skia` render antialiased badges without `libayatana-appindicator3-dev`.

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl + N` | New Chat |
| `Ctrl + F` | Focus Chat Search |
| `Ctrl + Shift + [` | Previous Chat |
| `Ctrl + Shift + ]` | Next Chat |
| `Ctrl + +` / `Ctrl + =` | Zoom In (+10%) |
| `Ctrl + -` | Zoom Out (-10%) |
| `Ctrl + 0` | Reset Zoom (100%) |
| `Ctrl + D` | Toggle Dark / Light Theme |
| `Ctrl + J` | Downloads Manager |
| `F5` / `Ctrl + R` | Reload |
| `F11` | Toggle Fullscreen |
| `Ctrl + Q` / `Alt + F4` | Quit |

## Build & Test Instructions

### System Prerequisites (Ubuntu 24.04 LTS / Debian)

```bash
sudo apt-get update
sudo apt-get install -y \
  pkg-config \
  libgtk-3-dev \
  libwebkit2gtk-4.1-dev \
  libpipewire-0.3-dev \
  libsoup-3.0-dev
```

### Build & Run

```bash
cd whatsapp-rs

# Run the full test suite (9 core + 1 ipc + 1 tray + 1 mpris + 1 portal-share + 23 integration/security tests)
cargo test --workspace

# Build stripped release binary
cargo build --release

# Launch
./target/release/whatsapp-desktop
```

### Packaging

```bash
./build.sh local      # Build release binary
./build.sh appimage   # Build WhatsApp-Desktop-x86_64.AppImage
./build.sh flatpak    # Build and install Flatpak
```

## Measured Metrics (Ubuntu 24.04, WebKitGTK 2.52.6, Wayland)

Measured on the stripped LTO release binary (`target/release/whatsapp-desktop`):

| Metric | Measured Value | Notes |
| :--- | :--- | :--- |
| **Stripped Release Binary** | **4.30 MiB** (`4,507,152` bytes) | Statically links `tokio`, `zbus`, `ashpd`, `tiny-skia`, `icu_*`, `mimalloc`, and embedded tray PNG. |
| **Startup Time (IPC ready)** | **25 ms** | Cold launch to bound single-instance Unix socket. |
| **Host UI Private RAM** | **50.4 MiB** (`82.5 MiB` PSS) | `whatsapp-desktop` process (`smaps_rollup`: `Private_Clean` + `Private_Dirty`). |
| **Total Idle Private RAM (all WebKitGTK processes)** | **374.9 MiB** (`483.8 MiB` PSS) | `whatsapp-desktop` (50.4 MiB) + `WebKitNetworkProcess` (28.1 MiB) + 2× `WebKitWebProcess` (296.4 MiB). WebKitGTK 2.52 spawns multiple web processes and has no Chromium `--renderer-process-limit=1` / `--max-old-space-size=256` flags. |
