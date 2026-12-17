# Feature Parity Checklist (`whatsapp-rs`)

- [ ] Single stripped binary, target < 2 MB — **Measured: 4.30 MiB (`4,507,152` bytes)** stripped LTO release binary (`target/release/whatsapp-desktop`). Larger than the 2 MB C++ target because Rust statically links `tokio`, `zbus`, `ashpd`, `tiny-skia`, `icu_*` IDNA/Unicode tables (`url`), and `mimalloc`, whereas C++ dynamically links Qt6 (`Core`/`Widgets`/`DBus`/`Network`).
- [ ] Idle RAM target < 170 MB — **Measured (`smaps_rollup`, 5s idle on `https://web.whatsapp.com`)**: Host UI process (`whatsapp-desktop`) = **50.4 MiB Private RAM** (`82.5 MiB PSS`); `WebKitNetworkProcess` = **28.1 MiB Private**; `WebKitWebProcess` (2 processes) = **296.4 MiB Private**; **Total = 374.9 MiB Private RAM (483.8 MiB PSS)** under WebKitGTK 2.52.6 (which spawns multiple `WebKitWebProcess` instances and lacks Chromium's `--renderer-process-limit=1` / `--max-old-space-size=256`).
- [x] Full WebRTC voice/video calling through the webview (`enable_webrtc`, `enable_media_stream`, `enable_mediasource`, permission gating for trusted origins)
- [x] Wayland + X11 screen/window sharing via portal/PipeWire (`ashpd` `ScreenCast` + `Monitor`/`Window` GTK picker)
- [x] Native call popout with instant window destruction (`PopoutWindow` with `Drop` teardown + `AppEvent::ClosePopout`)
- [x] Incoming-call desktop notification + urgency hint (`org.freedesktop.Notifications` urgency `2` + GTK `set_urgency_hint(true)`)
- [x] Domain whitelist (`web.whatsapp.com`, `*.whatsapp.com`, `*.whatsapp.net`), external links → default browser
- [x] `file://`/custom-scheme navigation blocked (`file://`, `qrc://`, `javascript:`, `data:`, `vbscript:` blocked)
- [x] `wa-media://` in-memory media streaming, origin-gated
- [x] Downloads manager, path-traversal defense, `0644` perms, `Ctrl+J` UI
- [x] CSV export injection defense (CWE-1236)
- [x] System tray with antialiased dynamic badge (1–9 circle, 10–99+ pill)
- [x] MPRIS2 media-key integration
- [x] Single-instance IPC (second launch focuses existing window, `SO_PEERCRED` verified)
- [x] System dark/light theme auto-sync (`org.freedesktop.portal.Settings` `color_scheme`)
- [x] All keyboard shortcuts from the original README table
- [x] Startup time < 1.0s — **Measured: 25 ms** from process spawn to single-instance IPC socket ready
- [x] 17 original tests pass + new security tests (6.4) pass (**36/36 workspace tests passing** + `cargo fuzz` clean)
