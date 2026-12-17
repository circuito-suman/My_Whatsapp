//! Isolated call popout window (`PopoutWindow`) with zero-latency `Drop` teardown.

use crate::scripts::CLIENT_INIT_SCRIPT;
use tao::dpi::LogicalSize;
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::unix::WindowExtUnix;
use tao::window::{Window, WindowBuilder};
use webkit2gtk::{SettingsExt, WebViewExt as WebkitWebViewExt};
use whatsapp_core::policy::{NavigationDecision, is_trusted_host, is_trusted_popout_url};
use wry::{
    PermissionKind, PermissionResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtUnix,
    WebViewExtUnix,
};

/// Isolated secondary window hosting `web.whatsapp.com/call/popout`.
pub struct PopoutWindow {
    window: Window,
    webview: Option<WebView>,
}

impl PopoutWindow {
    /// Creates an isolated popout call window sharing `web_context`.
    ///
    /// # Errors
    ///
    /// Returns `anyhow::Error` if the `tao` window or `wry` webview creation fails.
    pub fn new<T>(
        event_loop: &EventLoopWindowTarget<T>,
        web_context: &mut WebContext,
        initial_url: &str,
        on_close_requested: impl Fn() + 'static,
    ) -> anyhow::Result<Self> {
        let window = WindowBuilder::new()
            .with_title("WhatsApp Call")
            .with_inner_size(LogicalSize::new(720.0_f64, 520.0_f64))
            .with_min_inner_size(LogicalSize::new(400.0_f64, 300.0_f64))
            .build(event_loop)?;

        let vbox = window
            .default_vbox()
            .ok_or_else(|| anyhow::anyhow!("missing GTK default vbox on popout window"))?;

        let webview = WebViewBuilder::new_with_web_context(web_context)
            .with_url(initial_url)
            .with_autoplay(true)
            .with_clipboard(true)
            .with_initialization_script(CLIENT_INIT_SCRIPT)
            .with_navigation_handler(|nav_url| {
                if !is_trusted_popout_url(&nav_url) {
                    if std::env::var_os("WHATSAPP_TEST_MODE").is_none()
                        && matches!(
                            whatsapp_core::policy::evaluate_navigation(&nav_url, true, true),
                            NavigationDecision::OpenExternal
                        )
                    {
                        let _ = open::that_detached(&nav_url);
                    }
                    return false;
                }
                true
            })
            .with_permission_handler(|kind| match kind {
                PermissionKind::Camera
                | PermissionKind::Microphone
                | PermissionKind::DisplayCapture => PermissionResponse::Allow,
                _ => PermissionResponse::Default,
            })
            .build_gtk(&vbox)?;

        let webkit_wv = webview.webview();
        if let Some(settings) = WebkitWebViewExt::settings(&webkit_wv) {
            settings.set_enable_webrtc(true);
            settings.set_enable_media_stream(true);
            settings.set_media_playback_requires_user_gesture(false);
            settings.set_enable_dns_prefetching(false);
        }

        let title_win = window.gtk_window().clone();
        webkit_wv.connect_title_notify(move |wv| {
            use gtk::prelude::GtkWindowExt;
            if let Some(title) = wv.title()
                && !title.is_empty()
            {
                title_win.set_title(&title);
            }
        });

        let close_cb = std::rc::Rc::new(on_close_requested);
        let close_cb_clone = std::rc::Rc::clone(&close_cb);
        webkit_wv.connect_close(move |_| {
            close_cb_clone();
        });

        // Validate host immediately if non-blank
        if let Ok(parsed) = url::Url::parse(initial_url)
            && let Some(host) = parsed.host_str()
            && !is_trusted_host(host)
        {
            close_cb();
        }

        Ok(Self {
            window,
            webview: Some(webview),
        })
    }

    /// Returns the underlying `tao` `WindowId` for event routing.
    #[must_use]
    pub fn window_id(&self) -> tao::window::WindowId {
        self.window.id()
    }
}

impl Drop for PopoutWindow {
    fn drop(&mut self) {
        self.window.set_visible(false);
        // Drop webview before window so WebKitWebProcess shuts down without blank delay
        drop(self.webview.take());
    }
}
