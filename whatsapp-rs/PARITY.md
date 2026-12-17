# Feature Parity Checklist (`whatsapp-rs`)

- [ ] Single stripped binary, target < 2 MB (Rust binaries run larger than C++; justify and document final size)
- [ ] Idle RAM target < 170 MB (webview engines vary; measure and report actual number, don’t just assert it)
- [x] Full WebRTC voice/video calling through the webview (implemented in `webview-shell` via WebKitGTK `enable_webrtc` + `enable_media_stream` + permission gating; live call verification requires `libwebkit2gtk-4.1-dev` build)
- [ ] Wayland + X11 screen/window sharing via portal/PipeWire (`portal-share` crate implemented & tested; end-to-end webview integration requires `libwebkit2gtk-4.1-dev` build)
- [ ] Native call popout with instant window destruction (`PopoutWindow` implemented with `Drop` teardown; build requires `libwebkit2gtk-4.1-dev`)
- [ ] Incoming-call desktop notification + urgency hint (implemented via `zbus` `org.freedesktop.Notifications` + GTK urgency hint)
- [x] Domain whitelist (`web.whatsapp.com`, `*.whatsapp.com`, `*.whatsapp.net`), external links → default browser
- [x] `file://`/custom-scheme navigation blocked (`file://`, `qrc://`, `javascript:`, `data:` top-frame blocked)
- [x] `wa-media://` in-memory media streaming, origin-gated
- [x] Downloads manager, path-traversal defense, `0644` perms, `Ctrl+J` UI
- [x] CSV export injection defense (CWE-1236)
- [x] System tray with antialiased dynamic badge (1–9 circle, 10–99+ pill)
- [x] MPRIS2 media-key integration
- [x] Single-instance IPC (second launch focuses existing window, `SO_PEERCRED` verified)
- [x] System dark/light theme auto-sync (portal `org.freedesktop.portal.Settings` listener + `gsettings` fallback)
- [ ] All keyboard shortcuts from the original README table (wired in `webview-shell`; requires `libwebkit2gtk-4.1-dev` build to verify live)
- [ ] Startup time < 1.0s (to be measured after `libwebkit2gtk-4.1-dev` release build)
- [ ] 17 original tests pass + new security tests (6.4) pass
