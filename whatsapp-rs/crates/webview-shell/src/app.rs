//! Main desktop window, toolbar, shortcuts, `WebKitGTK` hardening, and event orchestration.

use crate::dialogs::{
    MediaGalleryPanel, save_exported_chat_csv, show_downloads_dialog, show_screen_share_picker,
    show_settings_dialog,
};
use crate::popout::PopoutWindow;
use crate::scheme::{IncomingCallNotice, handle_wa_media_request, play_media_file};
use crate::scripts::{
    CLIENT_INIT_SCRIPT, EXPORT_CHAT_IPC_SCRIPT, NEW_CHAT_SCRIPT, NEXT_CHAT_SCRIPT,
    PREV_CHAT_SCRIPT, SCAN_GALLERY_IPC_SCRIPT, SEARCH_SCRIPT, TOGGLE_MEDIA_SCRIPT,
    theme_sync_script,
};
use gtk::gdk;
use gtk::prelude::*;
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopProxy};
use tao::platform::unix::WindowExtUnix;
use tao::window::{Window, WindowBuilder, WindowId};
use time::OffsetDateTime;
use webkit2gtk::{
    CacheModel, HardwareAccelerationPolicy, SettingsExt, WebContextExt as WebkitWebContextExt,
    WebViewExt as WebkitWebViewExt,
};
use whatsapp_core::csv_export::ChatMessage;
use whatsapp_core::downloads::{
    DownloadItem, DownloadManagerCore, apply_secure_file_permissions, get_unique_file_path,
    sanitize_file_name,
};
use whatsapp_core::policy::{NavigationDecision, evaluate_navigation, is_trusted_popout_url};
use whatsapp_core::settings::{AppSettings, SettingsStore, ThemeMode, WindowGeometry};
use whatsapp_core::system::parse_unread_count_from_title;
use whatsapp_ipc::InstanceCommand;
use whatsapp_mpris::{MprisCommand, MprisController, PlaybackStatus};
use whatsapp_portal_share::{send_desktop_notification, start_screencast};
use whatsapp_tray::{TrayAction, TrayController};
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, WebContext, WebView,
    WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix,
};

const CHROME_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Events delivered to the `tao` event loop from IPC, `DBus`, webview JS, and toolbar actions.
#[derive(Debug)]
pub enum AppEvent {
    Ipc(InstanceCommand),
    Mpris(MprisCommand),
    IncomingCall(IncomingCallNotice),
    SystemThemeChanged(bool),
    OpenPopout(String),
    ClosePopout(WindowId),
    ExportMessages(Vec<ChatMessage>),
    GalleryUrls(Vec<String>),
    MediaPlaying(bool),
    DownloadCompleted {
        url: String,
        path: Option<PathBuf>,
        ok: bool,
    },
    Toolbar(ToolbarAction),
}

/// Toolbar and shortcut actions triggered on the GTK main thread.
#[derive(Debug, Clone, Copy)]
pub enum ToolbarAction {
    NewChat,
    Search,
    PrevChat,
    NextChat,
    ToggleGallery,
    ScanGallery,
    ExportChat,
    OpenDownloads,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ApplyCurrentTheme,
    ToggleTheme,
    ToggleStayOnTop(bool),
    OpenSettings,
    Reload,
    ToggleFullscreen,
    Quit,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WebIpcMsg {
    #[serde(rename = "mediaState")]
    MediaState { playing: bool },
    #[serde(rename = "exportChat")]
    ExportChat { messages: Vec<RawChatMessage> },
    #[serde(rename = "galleryItems")]
    GalleryItems { urls: Vec<String> },
}

#[derive(Deserialize)]
struct RawChatMessage {
    #[serde(default)]
    timestamp: String,
    #[serde(default)]
    sender: String,
    #[serde(default)]
    content: String,
}

/// Runs the desktop shell event loop until user exit.
///
/// # Errors
///
/// Returns `anyhow::Error` if GTK/WebView window creation fails.
#[allow(clippy::too_many_lines)]
pub fn run_desktop_shell(
    event_loop: EventLoop<AppEvent>,
    rt: tokio::runtime::Handle,
    settings_store: SettingsStore,
    initial_settings: &AppSettings,
    start_minimized_override: bool,
    mpris: std::sync::Arc<MprisController>,
) -> anyhow::Result<()> {
    let proxy = event_loop.create_proxy();

    // Prepare 0700 persistent profile and cache directories
    let proj_dirs = directories::ProjectDirs::from("com", "circuito-suman", "whatsapp-desktop")
        .ok_or_else(|| anyhow::anyhow!("cannot determine XDG directories"))?;
    let data_dir = proj_dirs.data_local_dir().join("WebKitProfile");
    let cache_dir = proj_dirs.cache_dir().to_path_buf();
    fs::create_dir_all(&data_dir)?;
    fs::create_dir_all(&cache_dir)?;
    fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o700))?;

    let mut web_context = WebContext::new(Some(data_dir));

    // Main window geometry
    let (init_w, init_h) = initial_settings
        .window_geometry
        .map_or((1280, 800), |g| (g.width.max(640), g.height.max(480)));

    let start_hidden = start_minimized_override || initial_settings.start_minimized;
    let window = WindowBuilder::new()
        .with_title("WhatsApp Desktop")
        .with_inner_size(LogicalSize::new(f64::from(init_w), f64::from(init_h)))
        .with_visible(!start_hidden)
        .build(&event_loop)?;

    let gtk_win = window.gtk_window();
    let main_vbox = window
        .default_vbox()
        .ok_or_else(|| anyhow::anyhow!("missing GTK default vbox"))?;

    // Toolbar + status widgets
    let (toolbar, zoom_label, status_label, pin_btn, theme_btn) =
        build_toolbar(&proxy, initial_settings.theme_mode != ThemeMode::Light);
    main_vbox.pack_start(&toolbar, false, false, 0);

    // Content row: WebView (left, expanding) + MediaGalleryPanel (right, hidden by default)
    let content_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let webview_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let proxy_gallery = proxy.clone();
    let gallery_panel = MediaGalleryPanel::new(move || {
        let _ = proxy_gallery.send_event(AppEvent::Toolbar(ToolbarAction::ScanGallery));
    });
    content_hbox.pack_start(&webview_box, true, true, 0);
    content_hbox.pack_end(&gallery_panel.container, false, false, 0);
    main_vbox.pack_start(&content_hbox, true, true, 0);

    // Shared state inside the GTK/tao main thread
    let settings_state = Rc::new(RefCell::new(initial_settings.clone()));
    let dl_core = Rc::new(RefCell::new(DownloadManagerCore::new(Some(
        initial_settings.download_directory.clone(),
    ))?));
    dl_core
        .borrow_mut()
        .set_auto_download_enabled(initial_settings.auto_download);

    let css_provider = gtk::CssProvider::new();
    if let Some(screen) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &css_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let is_dark = Rc::new(RefCell::new(
        initial_settings.theme_mode != ThemeMode::Light,
    ));
    apply_gtk_theme(&css_provider, *is_dark.borrow());

    let mut tray = TrayController::new().ok();
    let mut popouts: HashMap<WindowId, PopoutWindow> = HashMap::new();
    let mut last_call: Option<(String, Instant)> = None;
    let mut is_fullscreen = false;
    let mut force_close = false;

    // Keyboard shortcuts matching README table
    connect_shortcuts(gtk_win, proxy.clone());

    // Build hardened WebKitGTK webview
    let proxy_nav = proxy.clone();
    let proxy_popout = proxy.clone();
    let proxy_call = proxy.clone();
    let proxy_ipc = proxy.clone();
    let proxy_dl_done = proxy.clone();
    let status_lbl_load = status_label.clone();
    let dl_core_start = Rc::clone(&dl_core);
    let cache_dir_scheme = cache_dir.clone();
    let cache_dir_dl = cache_dir.clone();
    let rt_perm = rt.clone();

    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url("https://web.whatsapp.com")
        .with_user_agent(CHROME_USER_AGENT)
        .with_autoplay(true)
        .with_clipboard(true)
        .with_devtools(false)
        .with_initialization_script(CLIENT_INIT_SCRIPT)
        .with_asynchronous_custom_protocol("wa-media".to_owned(), move |_id, req, responder| {
            let call_proxy = proxy_call.clone();
            handle_wa_media_request(req, responder, cache_dir_scheme.clone(), move |notice| {
                let _ = call_proxy.send_event(AppEvent::IncomingCall(notice));
            });
        })
        .with_navigation_handler(move |url| match evaluate_navigation(&url, true, true) {
            NavigationDecision::Allow => true,
            NavigationDecision::OpenExternal => {
                if std::env::var_os("WHATSAPP_TEST_MODE").is_none() {
                    let _ = open::that_detached(&url);
                }
                false
            }
            NavigationDecision::Block => false,
        })
        .with_new_window_req_handler(move |url, _features| {
            if is_trusted_popout_url(&url) {
                let _ = proxy_popout.send_event(AppEvent::OpenPopout(url));
            } else if std::env::var_os("WHATSAPP_TEST_MODE").is_none() {
                let _ = open::that_detached(&url);
            }
            NewWindowResponse::Deny
        })
        .with_permission_handler(move |kind| match kind {
            PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::Notifications => {
                PermissionResponse::Allow
            }
            PermissionKind::DisplayCapture => {
                if let Some(target) = show_screen_share_picker() {
                    let rt_inner = rt_perm.clone();
                    let granted =
                        rt_inner.block_on(async { start_screencast(target).await.is_ok() });
                    if granted {
                        PermissionResponse::Allow
                    } else {
                        PermissionResponse::Deny
                    }
                } else {
                    PermissionResponse::Deny
                }
            }
            _ => PermissionResponse::Default,
        })
        .with_download_started_handler(move |url, dest| {
            let suggested = dest
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("attachment")
                .to_owned();
            let is_preview = suggested.starts_with("__wa_media_play_");
            let clean_name = sanitize_file_name(&suggested, "");
            let target_dir = if is_preview {
                cache_dir_dl.join("temp_media")
            } else {
                dl_core_start.borrow().download_directory().to_path_buf()
            };
            if let Ok(unique) = get_unique_file_path(&target_dir, &clean_name) {
                dest.clone_from(&unique);
                if !is_preview {
                    let mut core = dl_core_start.borrow_mut();
                    core.record_download(DownloadItem {
                        id: url,
                        file_name: clean_name,
                        full_path: unique,
                        total_bytes: 0,
                        received_bytes: 0,
                        progress: 0,
                        timestamp_ms: i64::try_from(
                            OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000,
                        )
                        .unwrap_or(0),
                        is_completed: false,
                        is_failed: false,
                        mime_type: String::new(),
                    });
                }
                true
            } else {
                false
            }
        })
        .with_download_completed_handler(move |url, path, ok| {
            let _ = proxy_dl_done.send_event(AppEvent::DownloadCompleted { url, path, ok });
        })
        .with_ipc_handler(move |req| {
            if let Ok(msg) = serde_json::from_str::<WebIpcMsg>(req.body()) {
                match msg {
                    WebIpcMsg::MediaState { playing } => {
                        let _ = proxy_ipc.send_event(AppEvent::MediaPlaying(playing));
                    }
                    WebIpcMsg::ExportChat { messages } => {
                        let mapped = messages
                            .into_iter()
                            .map(|m| ChatMessage {
                                timestamp: m.timestamp,
                                sender: m.sender,
                                content: m.content,
                            })
                            .collect();
                        let _ = proxy_ipc.send_event(AppEvent::ExportMessages(mapped));
                    }
                    WebIpcMsg::GalleryItems { urls } => {
                        let _ = proxy_ipc.send_event(AppEvent::GalleryUrls(urls));
                    }
                }
            }
        })
        .with_on_page_load_handler(move |ev, _url| match ev {
            PageLoadEvent::Started => status_lbl_load.set_text("Connecting..."),
            PageLoadEvent::Finished => {
                status_lbl_load.set_text("Connected");
                let _ = proxy_nav.send_event(AppEvent::Toolbar(ToolbarAction::ApplyCurrentTheme));
            }
        })
        .build_gtk(&webview_box)?;

    // Configure WebKitGTK settings & lean DocumentBrowser cache model
    let webkit_wv = webview.webview();
    if let Some(ctx) = webkit_wv.context() {
        ctx.set_cache_model(CacheModel::DocumentBrowser);
    }
    if let Some(settings) = WebkitWebViewExt::settings(&webkit_wv) {
        settings.set_enable_webrtc(true);
        settings.set_enable_media_stream(true);
        settings.set_enable_mediasource(true);
        settings.set_enable_media_capabilities(true);
        settings.set_media_playback_requires_user_gesture(false);
        settings.set_enable_webgl(true);
        settings.set_enable_dns_prefetching(false);
        settings.set_enable_offline_web_application_cache(false);
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
    }

    // Apply initial zoom & theme
    let init_zoom = initial_settings.zoom_factor;
    let _ = webview.zoom(init_zoom);
    #[allow(clippy::cast_possible_truncation)]
    zoom_label.set_text(&format!("{}%", (init_zoom * 100.0).round() as i32));
    let _ = webview.evaluate_script(&theme_sync_script(*is_dark.borrow()));

    // Keep tray unread badge synced with page title
    let title_win = gtk_win.clone();
    let title_unread = Rc::new(RefCell::new(0_u32));
    let title_unread_clone = Rc::clone(&title_unread);
    webkit_wv.connect_title_notify(move |wv| {
        let raw_title = wv.title().map(|s| s.to_string()).unwrap_or_default();
        let count = parse_unread_count_from_title(&raw_title);
        *title_unread_clone.borrow_mut() = count;
        if count > 0 {
            title_win.set_title(&format!("({count}) WhatsApp Desktop"));
        } else {
            title_win.set_title("WhatsApp Desktop");
        }
    });

    // Show widgets (keep gallery hidden initially)
    main_vbox.show_all();
    gallery_panel.container.hide();

    // Background 30s memory reclamation + tray polling via GLib timeout
    let proxy_tray = proxy.clone();
    let tray_rc = Rc::new(RefCell::new(tray.take()));
    let tray_poll_rc = Rc::clone(&tray_rc);
    let title_unread_poll = Rc::clone(&title_unread);
    let last_badged = Rc::new(RefCell::new(0_u32));
    gtk::glib::timeout_add_local(Duration::from_millis(200), move || {
        if let Some(ref mut tray_ctrl) = *tray_poll_rc.borrow_mut() {
            let unread = *title_unread_poll.borrow();
            if *last_badged.borrow() != unread {
                let _ = tray_ctrl.set_unread_count(unread);
                *last_badged.borrow_mut() = unread;
            }
            for action in tray_ctrl.poll_actions() {
                match action {
                    TrayAction::ToggleVisibility => {
                        let _ = proxy_tray.send_event(AppEvent::Ipc(InstanceCommand::Show));
                    }
                    TrayAction::NewChat => {
                        let _ = proxy_tray.send_event(AppEvent::Toolbar(ToolbarAction::NewChat));
                    }
                    TrayAction::ToggleTheme => {
                        let _ =
                            proxy_tray.send_event(AppEvent::Toolbar(ToolbarAction::ToggleTheme));
                    }
                    TrayAction::OpenDownloads => {
                        let _ =
                            proxy_tray.send_event(AppEvent::Toolbar(ToolbarAction::OpenDownloads));
                    }
                    TrayAction::OpenSettings => {
                        let _ =
                            proxy_tray.send_event(AppEvent::Toolbar(ToolbarAction::OpenSettings));
                    }
                    TrayAction::MuteToggled(_) => {}
                    TrayAction::Quit => {
                        let _ = proxy_tray.send_event(AppEvent::Toolbar(ToolbarAction::Quit));
                    }
                }
            }
        }
        gtk::glib::ControlFlow::Continue
    });

    gtk::glib::timeout_add_local(Duration::from_secs(30), || {
        reclaim_allocator_memory();
        gtk::glib::ControlFlow::Continue
    });

    let _ = theme_btn;
    let _ = pin_btn;

    event_loop.run(move |event, event_loop_target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if let Some(pop) = popouts.remove(&window_id) {
                    drop(pop);
                    return;
                }
                if window_id == window.id() {
                    if force_close || !settings_state.borrow().close_to_tray {
                        save_geometry(&window, &settings_state, &settings_store);
                        *control_flow = ControlFlow::Exit;
                    } else {
                        save_geometry(&window, &settings_state, &settings_store);
                        window.set_visible(false);
                        reclaim_allocator_memory();
                    }
                }
            }
            Event::UserEvent(app_event) => match app_event {
                AppEvent::Ipc(InstanceCommand::Show) | AppEvent::Mpris(MprisCommand::Raise) => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                    window.gtk_window().present();
                }
                AppEvent::Mpris(MprisCommand::Quit) => {
                    force_close = true;
                    save_geometry(&window, &settings_state, &settings_store);
                    *control_flow = ControlFlow::Exit;
                }
                AppEvent::Mpris(
                    MprisCommand::PlayPause
                    | MprisCommand::Play
                    | MprisCommand::Pause
                    | MprisCommand::Stop,
                ) => {
                    let _ = webview.evaluate_script(TOGGLE_MEDIA_SCRIPT);
                }
                AppEvent::MediaPlaying(playing) => {
                    let status = if playing {
                        PlaybackStatus::Playing
                    } else {
                        PlaybackStatus::Paused
                    };
                    let mpris_clone = std::sync::Arc::clone(&mpris);
                    rt.spawn(async move {
                        let _ = mpris_clone.set_playback_status(status).await;
                    });
                }
                AppEvent::IncomingCall(notice) => {
                    let muted = tray_rc
                        .borrow()
                        .as_ref()
                        .is_some_and(TrayController::is_muted);
                    if muted || !settings_state.borrow().notifications_enabled {
                        return;
                    }
                    let should_notify = last_call.as_ref().is_none_or(|(prev, ts)| {
                        prev != &notice.caller_name || ts.elapsed() >= Duration::from_secs(25)
                    });
                    if should_notify {
                        last_call = Some((notice.caller_name.clone(), Instant::now()));
                        let body = if notice.is_video {
                            "Incoming video call"
                        } else {
                            "Incoming voice call"
                        };
                        let icon_str = notice
                            .avatar_path
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned());
                        let caller = notice.caller_name;
                        rt.spawn(async move {
                            let _ =
                                send_desktop_notification(&caller, body, icon_str.as_deref(), true)
                                    .await;
                        });
                        window.gtk_window().set_urgency_hint(true);
                        window.gtk_window().present();
                    }
                }
                AppEvent::SystemThemeChanged(dark) => {
                    if settings_state.borrow().theme_mode == ThemeMode::System {
                        *is_dark.borrow_mut() = dark;
                        apply_gtk_theme(&css_provider, dark);
                        let _ = webview.evaluate_script(&theme_sync_script(dark));
                    }
                }
                AppEvent::OpenPopout(url) => {
                    let proxy_close = proxy.clone();
                    let id_slot: Rc<std::cell::Cell<Option<WindowId>>> =
                        Rc::new(std::cell::Cell::new(None));
                    let id_slot_cb = Rc::clone(&id_slot);
                    if let Ok(pop) =
                        PopoutWindow::new(event_loop_target, &mut web_context, &url, move || {
                            if let Some(id) = id_slot_cb.get() {
                                let _ = proxy_close.send_event(AppEvent::ClosePopout(id));
                            }
                        })
                    {
                        let id = pop.window_id();
                        id_slot.set(Some(id));
                        popouts.insert(id, pop);
                    }
                }
                AppEvent::ClosePopout(id) => {
                    popouts.remove(&id);
                }
                AppEvent::ExportMessages(messages) => {
                    save_exported_chat_csv(&messages);
                }
                AppEvent::GalleryUrls(urls) => {
                    gallery_panel.set_items(&urls);
                }
                AppEvent::DownloadCompleted { url, path, ok } => {
                    if let Some(ref dest) = path {
                        let _ = apply_secure_file_permissions(dest);
                        let is_preview = dest
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("__wa_media_play_"));
                        if is_preview && ok {
                            let _ = play_media_file(dest);
                            return;
                        }
                    }
                    let mut fname = String::new();
                    if let Some(item) = dl_core
                        .borrow_mut()
                        .history_mut()
                        .iter_mut()
                        .find(|i| i.id == url)
                    {
                        item.is_completed = ok;
                        item.is_failed = !ok;
                        if ok {
                            item.progress = 100;
                        }
                        fname.clone_from(&item.file_name);
                    }
                    if ok && settings_state.borrow().notifications_enabled {
                        let body = format!("Saved: {fname}");
                        rt.spawn(async move {
                            let _ = send_desktop_notification(
                                "Download Complete",
                                &body,
                                Some("document-save"),
                                false,
                            )
                            .await;
                        });
                    }
                }
                AppEvent::Toolbar(action) => match action {
                    ToolbarAction::NewChat => {
                        let _ = webview.evaluate_script(NEW_CHAT_SCRIPT);
                    }
                    ToolbarAction::Search => {
                        let _ = webview.evaluate_script(SEARCH_SCRIPT);
                    }
                    ToolbarAction::PrevChat => {
                        let _ = webview.evaluate_script(PREV_CHAT_SCRIPT);
                    }
                    ToolbarAction::NextChat => {
                        let _ = webview.evaluate_script(NEXT_CHAT_SCRIPT);
                    }
                    ToolbarAction::ToggleGallery => {
                        if gallery_panel.container.is_visible() {
                            gallery_panel.container.hide();
                        } else {
                            gallery_panel.container.show_all();
                            let _ = webview.evaluate_script(SCAN_GALLERY_IPC_SCRIPT);
                        }
                    }
                    ToolbarAction::ScanGallery => {
                        let _ = webview.evaluate_script(SCAN_GALLERY_IPC_SCRIPT);
                    }
                    ToolbarAction::ExportChat => {
                        let _ = webview.evaluate_script(EXPORT_CHAT_IPC_SCRIPT);
                    }
                    ToolbarAction::OpenDownloads => {
                        let core = dl_core.borrow();
                        show_downloads_dialog(core.download_directory(), core.history());
                    }
                    ToolbarAction::ZoomIn => {
                        let next = (settings_state.borrow().zoom_factor + 0.1).min(2.0);
                        update_zoom(&webview, &settings_state, &zoom_label, next);
                    }
                    ToolbarAction::ZoomOut => {
                        let next = (settings_state.borrow().zoom_factor - 0.1).max(0.5);
                        update_zoom(&webview, &settings_state, &zoom_label, next);
                    }
                    ToolbarAction::ZoomReset => {
                        update_zoom(&webview, &settings_state, &zoom_label, 1.0);
                    }
                    ToolbarAction::ApplyCurrentTheme => {
                        let _ = webview.evaluate_script(&theme_sync_script(*is_dark.borrow()));
                    }
                    ToolbarAction::ToggleTheme => {
                        let next_dark = !*is_dark.borrow();
                        *is_dark.borrow_mut() = next_dark;
                        {
                            let mut st = settings_state.borrow_mut();
                            st.theme_mode = if next_dark {
                                ThemeMode::Dark
                            } else {
                                ThemeMode::Light
                            };
                            let _ = settings_store.save(&st);
                        }
                        apply_gtk_theme(&css_provider, next_dark);
                        let _ = webview.evaluate_script(&theme_sync_script(next_dark));
                    }
                    ToolbarAction::ToggleStayOnTop(pinned) => {
                        window.set_always_on_top(pinned);
                    }
                    ToolbarAction::OpenSettings => {
                        let current = settings_state.borrow().clone();
                        if let Some(updated) = show_settings_dialog(&current) {
                            let _ = dl_core
                                .borrow_mut()
                                .set_download_directory(updated.download_directory.clone());
                            dl_core
                                .borrow_mut()
                                .set_auto_download_enabled(updated.auto_download);
                            update_zoom(
                                &webview,
                                &settings_state,
                                &zoom_label,
                                updated.zoom_factor,
                            );
                            let dark = match updated.theme_mode {
                                ThemeMode::Dark => true,
                                ThemeMode::Light => false,
                                ThemeMode::System => *is_dark.borrow(),
                            };
                            *is_dark.borrow_mut() = dark;
                            apply_gtk_theme(&css_provider, dark);
                            let _ = webview.evaluate_script(&theme_sync_script(dark));
                            *settings_state.borrow_mut() = updated.clone();
                            let _ = settings_store.save(&updated);
                        }
                    }
                    ToolbarAction::Reload => {
                        webview.webview().reload();
                    }
                    ToolbarAction::ToggleFullscreen => {
                        is_fullscreen = !is_fullscreen;
                        if is_fullscreen {
                            window.gtk_window().fullscreen();
                        } else {
                            window.gtk_window().unfullscreen();
                        }
                    }
                    ToolbarAction::Quit => {
                        force_close = true;
                        save_geometry(&window, &settings_state, &settings_store);
                        *control_flow = ControlFlow::Exit;
                    }
                },
            },
            _ => {}
        }
    });
}

fn update_zoom(
    webview: &WebView,
    settings_state: &Rc<RefCell<AppSettings>>,
    zoom_label: &gtk::Label,
    zoom: f64,
) {
    let clamped = zoom.clamp(0.5, 2.0);
    settings_state.borrow_mut().zoom_factor = clamped;
    let _ = webview.zoom(clamped);
    #[allow(clippy::cast_possible_truncation)]
    zoom_label.set_text(&format!("{}%", (clamped * 100.0).round() as i32));
}

fn save_geometry(
    window: &Window,
    settings_state: &Rc<RefCell<AppSettings>>,
    store: &SettingsStore,
) {
    let size = window.inner_size();
    let pos = window.outer_position().ok();
    let mut st = settings_state.borrow_mut();
    st.window_geometry = Some(WindowGeometry {
        width: size.width,
        height: size.height,
        x: pos.map(|p| p.x),
        y: pos.map(|p| p.y),
    });
    let _ = store.save(&st);
}

fn reclaim_allocator_memory() {
    // SAFETY: `mi_collect(true)` safely forces mimalloc to purge unused OS pages
    // back to the kernel without invalidating any live allocations.
    unsafe {
        libmimalloc_sys::mi_collect(true);
    }
}

fn build_toolbar(
    proxy: &EventLoopProxy<AppEvent>,
    _initial_dark: bool,
) -> (
    gtk::Box,
    gtk::Label,
    gtk::Label,
    gtk::ToggleButton,
    gtk::Button,
) {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.set_widget_name("wa-toolbar");
    bar.set_margin_top(4);
    bar.set_margin_bottom(4);
    bar.set_margin_start(8);
    bar.set_margin_end(8);

    let add_btn = |label: &str, tooltip: &str, action: ToolbarAction| {
        let btn = gtk::Button::with_label(label);
        btn.set_relief(gtk::ReliefStyle::None);
        btn.set_tooltip_text(Some(tooltip));
        let p = proxy.clone();
        btn.connect_clicked(move |_| {
            let _ = p.send_event(AppEvent::Toolbar(action));
        });
        btn
    };

    let new_chat = add_btn(
        "New Chat",
        "Start New Chat (Ctrl+N)",
        ToolbarAction::NewChat,
    );
    let gallery = add_btn(
        "Gallery",
        "Toggle Media Gallery",
        ToolbarAction::ToggleGallery,
    );
    let export = add_btn(
        "Export CSV",
        "Export Current Chat to CSV",
        ToolbarAction::ExportChat,
    );
    let downloads = add_btn(
        "Downloads",
        "Downloads Manager (Ctrl+J)",
        ToolbarAction::OpenDownloads,
    );
    let zoom_out = add_btn("−", "Zoom Out (Ctrl+-)", ToolbarAction::ZoomOut);
    let zoom_label = gtk::Label::new(Some("100%"));
    zoom_label.set_width_chars(5);
    let zoom_in = add_btn("+", "Zoom In (Ctrl++)", ToolbarAction::ZoomIn);
    let theme_btn = add_btn(
        "🌓",
        "Toggle Dark / Light Theme (Ctrl+D)",
        ToolbarAction::ToggleTheme,
    );

    let pin_btn = gtk::ToggleButton::with_label("📌");
    pin_btn.set_relief(gtk::ReliefStyle::None);
    pin_btn.set_tooltip_text(Some("Always on Top"));
    let p_pin = proxy.clone();
    pin_btn.connect_toggled(move |b| {
        let _ = p_pin.send_event(AppEvent::Toolbar(ToolbarAction::ToggleStayOnTop(
            b.is_active(),
        )));
    });

    let settings_btn = add_btn("⚙", "Preferences & Settings", ToolbarAction::OpenSettings);

    let status_label = gtk::Label::new(Some("Ready"));
    status_label.set_widget_name("wa-status");

    bar.pack_start(&new_chat, false, false, 0);
    bar.pack_start(&gallery, false, false, 0);
    bar.pack_start(&export, false, false, 0);
    bar.pack_start(&downloads, false, false, 0);
    bar.pack_start(
        &gtk::Separator::new(gtk::Orientation::Vertical),
        false,
        false,
        4,
    );
    bar.pack_start(&zoom_out, false, false, 0);
    bar.pack_start(&zoom_label, false, false, 0);
    bar.pack_start(&zoom_in, false, false, 0);
    bar.pack_start(
        &gtk::Separator::new(gtk::Orientation::Vertical),
        false,
        false,
        4,
    );
    bar.pack_start(&theme_btn, false, false, 0);
    bar.pack_start(&pin_btn, false, false, 0);
    bar.pack_start(&settings_btn, false, false, 0);
    bar.pack_end(&status_label, false, false, 4);

    (bar, zoom_label, status_label, pin_btn, theme_btn)
}

fn apply_gtk_theme(provider: &gtk::CssProvider, dark: bool) {
    let css = if dark {
        "#wa-toolbar { background-color: #202c33; border-bottom: 1px solid #2a3942; color: #e9edef; }
         #wa-toolbar button { color: #e9edef; }
         #wa-status { color: #8696a0; font-size: 11px; }"
    } else {
        "#wa-toolbar { background-color: #f0f2f5; border-bottom: 1px solid #d1d7db; color: #111b21; }
         #wa-toolbar button { color: #111b21; }
         #wa-status { color: #667781; font-size: 11px; }"
    };
    let _ = provider.load_from_data(css.as_bytes());
}

fn connect_shortcuts(gtk_win: &gtk::ApplicationWindow, proxy: EventLoopProxy<AppEvent>) {
    gtk_win.connect_key_press_event(move |_, ev| {
        let state = ev.state();
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = state.contains(gdk::ModifierType::MOD1_MASK);
        let key = ev.keyval();

        if (ctrl && key == gdk::keys::constants::q) || (alt && key == gdk::keys::constants::F4) {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::Quit));
            return gtk::glib::Propagation::Stop;
        }
        if key == gdk::keys::constants::F11 {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::ToggleFullscreen));
            return gtk::glib::Propagation::Stop;
        }
        if key == gdk::keys::constants::F5 || (ctrl && key == gdk::keys::constants::r) {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::Reload));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::j {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::OpenDownloads));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::d {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::ToggleTheme));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && (key == gdk::keys::constants::plus || key == gdk::keys::constants::equal) {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::ZoomIn));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::minus {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::ZoomOut));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::_0 {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::ZoomReset));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::n {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::NewChat));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && key == gdk::keys::constants::f {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::Search));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && shift && key == gdk::keys::constants::braceleft {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::PrevChat));
            return gtk::glib::Propagation::Stop;
        }
        if ctrl && shift && key == gdk::keys::constants::braceright {
            let _ = proxy.send_event(AppEvent::Toolbar(ToolbarAction::NextChat));
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
}
