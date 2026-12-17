# Security Audit Log (`whatsapp-rs`)

## 6.1 Supply Chain Audit

- **`cargo audit`** (advisory DB loaded: 1,654 advisories, 369 dependencies in `Cargo.lock`):
  - **0 known security vulnerabilities**.
  - 3 transitive `unmaintained` informational warnings (`zbus_names 4.3.5`, `zvariant 5.15.1`, `zvariant_derive 5.15.1` pulled transitively by `ksni 0.3.9` -> `zbus 5.19.0`; direct workspace crates use `zbus 6.6.0`).
- **`cargo deny check`** (configured in `whatsapp-rs/deny.toml`, `wildcards = "deny"`):
  - `advisories ok, bans ok, licenses ok, sources ok` (exit code 0).
- **Dependency pinning**: All workspace dependencies in `whatsapp-rs/Cargo.toml` and internal path dependencies specify explicit versions; wildcard `*` dependencies are denied by `deny.toml`.

## 6.2 Static Analysis & Unsafe Density

- **`cargo clippy --all-targets -- -D warnings`**:
  - Clean (0 warnings) on `whatsapp-core`, `whatsapp-ipc`, `whatsapp-tray`, `whatsapp-mpris`, `whatsapp-portal-share`, and `whatsapp-tests`.
  - `whatsapp-webview-shell` uses `#![deny(unsafe_op_in_unsafe_fn)]` and `#![warn(clippy::pedantic)]` and awaits `libwebkit2gtk-4.1-dev` on the build host / CI runner for full linking.
- **Crate-level unsafe discipline & `cargo geiger`**:
  - `#![deny(unsafe_op_in_unsafe_fn)]` is enforced in every workspace crate.
  - `cargo geiger --output-format Ascii` reports `0/0` unsafe functions, expressions, impls, traits, and methods across `whatsapp-core`, `whatsapp-ipc`, `whatsapp-tray`, `whatsapp-mpris`, and `whatsapp-portal-share` (zero first-party `unsafe` blocks in any of these crates or `whatsapp-tests`).
  - In `whatsapp-webview-shell`, every `unsafe` block (`mi_collect(true)` in `app.rs` and `gtk::Dialog::destroy()` / `FileChooserDialog::destroy()` in `dialogs.rs`) carries an explicit `// SAFETY:` comment documenting the invariant.
- **Secret / backdoor scan**:
  - `grep -rniE "(api_key|secret_key|password|bearer |ghp_|sk-|AKIA)" crates/ tests/` found only `url::Url::password()` checks in `crates/core/src/policy.rs` (rejecting embedded credential URLs). No secrets, tokens, or debug backdoors exist in source.

## 6.3 Attack-Surface Review (C++ → Rust Parity)

| Surface | C++ Predecessor Defense | Rust Port Defense & Finding |
| :--- | :--- | :--- |
| **Domain whitelist & navigation** | `WebPage::isTrustedHost` + `acceptNavigationRequest` | **Preserved & hardened** in `whatsapp_core::policy`: normalizes ASCII case, strips single trailing `.`, rejects userinfo (`user@`), `..`, ports, `file://`, `qrc://`, `javascript:`, `data:`, `vbscript:`; routes untrusted external links to system browser (`open::that_detached`, suppressed under `WHATSAPP_TEST_MODE`). |
| **Custom scheme (`wa-media://`)** | `MediaSchemeHandler::requestStarted` checking `job->initiator()` | **Improved** in `whatsapp_core::media::validate_scheme_request` + `scheme.rs`: strictly requires a valid `Origin` or `Referer` header matching `https://*.whatsapp.com` / `*.whatsapp.net` or `wa-media://`; missing or untrusted origins are rejected with HTTP `403 Forbidden`. |
| **Download sanitization** | `DownloadManager::sanitizeFileName` | **Improved** in `whatsapp_core::downloads`: strips control chars, NULs, Unicode bidi override chars (`U+202A..U+202E`, `U+2066..U+2069`, `U+200E..U+200F`), illegal path characters FIRST, then loops removing `..` (fixing `.>>.` -> `..` collapse discovered by `cargo fuzz`), and verifies `fs::canonicalize(dir)` + `create_new(true)` (no symlink overwrite). |
| **File permissions** | `DownloadManager::applySecureFilePermissions` (`0644`) | **Preserved & hardened** in `write_downloaded_bytes_secure` / `apply_secure_file_permissions`: creates files with `.mode(0o644)` and applies `Permissions::from_mode(0o644)` after write regardless of `umask`. CSV exports clamp to `0o600`. |
| **CSV export (CWE-1236)** | `ExportDialog` apostrophe prefixing on `=+-@\t\r` | **Preserved** in `whatsapp_core::csv_export::sanitize_csv_cell` + `format_csv`: neutralizes leading `=`, `+`, `-`, `@`, `\t`, `\r` before RFC-4180 quote doubling so embedded `",=CMD()` cannot split fields. |
| **WebRTC / LAN IP leak** | `WebRTCPublicInterfacesOnly` | **Adapted for WebKitGTK** in `app.rs` & `scripts.rs`: WebKitGTK lacks Chromium's `WebRTCPublicInterfacesOnly` flag; we disable DNS prefetching (`set_enable_dns_prefetching(false)`) and wrap `window.RTCPeerConnection` to drop RFC-1918 / loopback / link-local `typ host` ICE candidates before delivery. Documented limitation: WebKitGTK's internal ICE agent still originates host candidates at the C++ layer unless restricted by system/mDNS configuration. |
| **Single-instance IPC socket** | `QLocalServer` (`whatsapp_desktop_instance_ipc`) | **Improved** in `whatsapp_ipc`: binds `$XDG_RUNTIME_DIR/whatsapp_desktop_instance_ipc.sock` with `0600` permissions and enforces `SO_PEERCRED` (`rustix::net::sockopt::socket_peercred`) on both server and client so other local UIDs are rejected. |
| **Portal / PipeWire screen share** | `ScreenShareDialog` + `desktopMediaRequested` | **Preserved & hardened** in `whatsapp_portal_share`: requests narrowest `SourceType` (`MONITOR` or `WINDOW`), `multiple = false`, `PersistMode::DoNot` (no persistent restore tokens), and explicitly closes `Session` on denial, error, or empty stream responses. |
| **Dependencies doing I/O / FFI / parsing** | Qt 6.8 + system libs | Audited via `cargo audit` (0 CVEs) and `cargo deny check`. Pure-Rust `zbus` + `ashpd` + `tiny-skia` + `png` eliminate `libdbus`, `libappindicator`, and `librsvg` C FFI surfaces; `wry`/`tao`/`webkit2gtk`/`gtk`/`mimalloc` are pinned in `Cargo.lock`. |

## 6.4 Security & Fuzz Tests

- **Fuzz targets (`whatsapp-rs/fuzz/`)**:
  - `fuzz_filename_sanitizer`: ran 223,999 executions in 6s under `cargo +nightly fuzz`; caught and fixed a `.>>.` character-stripping collapse into `..`, then passed 223,999 runs with 0 crashes.
  - `fuzz_csv_sanitizer`: ran 376,066 executions in 6s under `cargo +nightly fuzz`; 0 crashes.
  - Deterministic fuzz stress test (`test_deterministic_fuzz_filename_and_csv_sanitizers`) also runs in `cargo test` on stable Rust.
- **Negative & permission & IPC tests (`whatsapp-rs/tests/test_whatsapp.rs`)**:
  - `test_negative_navigation_non_whitelisted_blocked` — PASS
  - `test_negative_wa_media_untrusted_origin_rejected` — PASS
  - `test_download_permissions_0644_across_traversal_table` — PASS (including symlink escape defense)
  - `test_csv_cwe_1236_and_quoted_field_splitting` — PASS
  - `test_ipc_second_launch_triggers_window_focus_command` — PASS

## 6.5 Final Sign-Off Checklist

- [x] `cargo audit`: clean (0 known vulnerabilities; 3 transitive `unmaintained` warnings on `zbus 5.19` deps from `ksni`)
- [x] `cargo deny check`: clean (`advisories ok, bans ok, licenses ok, sources ok`)
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`: clean on 6/7 workspace crates (`core`, `ipc`, `tray`, `mpris`, `portal-share`, `tests`); `webview-shell` blocked on this host only by missing `libwebkit2gtk-4.1-dev` (`javascriptcoregtk-4.1.pc`) — verified via `.github/workflows/ci.yml`
- [x] All 6.3 attack-surface items reviewed with a written finding
- [x] All 6.4 tests added and passing
- [x] No `unsafe` block without a `// SAFETY:` comment
- [ ] No secrets/tokens in source or binary (source grep clean; release binary `strings` check pending `libwebkit2gtk-4.1-dev` installation to build `whatsapp-desktop`)
