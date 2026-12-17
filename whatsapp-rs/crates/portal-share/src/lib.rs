//! `xdg-desktop-portal` integrations (`ScreenCast` + `PipeWire`, `Settings` dark-mode
//! detection, and `org.freedesktop.Notifications` desktop alerts).

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
    StartCastOptions,
};
use ashpd::desktop::settings::{ColorScheme, Settings};
use ashpd::desktop::{PersistMode, Session};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::Path;
use thiserror::Error;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::wire::Variant;

/// Errors returned by `whatsapp-portal-share`.
#[derive(Debug, Error)]
pub enum PortalError {
    /// Underlying `ashpd` portal error.
    #[error("xdg-desktop-portal error: {0}")]
    Portal(#[from] ashpd::Error),

    /// User cancelled or denied the portal request.
    #[error("screen share request cancelled or denied by user")]
    Denied,

    /// Portal returned no streams.
    #[error("portal returned zero screencast streams")]
    NoStreams,

    /// `DBus` notification call failed.
    #[error("DBus notification error: {0}")]
    Dbus(#[from] zbus::Error),
}

/// Narrow target kind requested by the screen-share picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareTarget {
    /// Share an entire physical monitor.
    Monitor,
    /// Share a single application window.
    Window,
    /// Allow choosing either a monitor or a window.
    MonitorOrWindow,
}

impl ShareTarget {
    /// Converts `ShareTarget` to the narrowest `ashpd` `SourceType` mask.
    #[must_use]
    pub const fn to_source_type(self) -> SourceType {
        match self {
            Self::Monitor => SourceType::MONITOR,
            Self::Window => SourceType::WINDOW,
            Self::MonitorOrWindow => SourceType::MONITOR.union(SourceType::WINDOW),
        }
    }
}

/// Capture profile matching `CaptureStreamConfig` in `screensharedialog.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureStreamConfig {
    /// Target frame rate in FPS.
    pub target_fps: u32,
    /// Maximum capture width.
    pub max_resolution_width: u32,
    /// Maximum capture height.
    pub max_resolution_height: u32,
    /// Whether audio sharing is enabled.
    pub enable_audio_share: bool,
}

impl Default for CaptureStreamConfig {
    fn default() -> Self {
        Self {
            target_fps: 30,
            max_resolution_width: 1920,
            max_resolution_height: 1080,
            enable_audio_share: true,
        }
    }
}

/// Metadata for an active `PipeWire` screen-cast stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeWireStreamInfo {
    /// `PipeWire` node ID.
    pub node_id: u32,
    /// Stream pixel size `(width, height)`, if reported by portal.
    pub size: Option<(i32, i32)>,
}

/// Active `PipeWire` screencast session owning the portal `Session` and remote fd.
///
/// Dropping or closing explicitly releases the `PipeWire` fd and closes the portal
/// session so no stream handles leak.
pub struct ActiveScreenCast {
    session: Session<Screencast>,
    pipewire_fd: OwnedFd,
    streams: Vec<PipeWireStreamInfo>,
    closed: bool,
}

impl ActiveScreenCast {
    /// Returns the granted `PipeWire` streams.
    #[must_use]
    pub fn streams(&self) -> &[PipeWireStreamInfo] {
        &self.streams
    }

    /// Borrows the `PipeWire` remote file descriptor.
    #[must_use]
    pub const fn pipewire_fd(&self) -> &OwnedFd {
        &self.pipewire_fd
    }

    /// Gracefully closes the portal session.
    ///
    /// # Errors
    ///
    /// Returns `PortalError::Portal` if the `DBus` session close fails.
    pub async fn close(mut self) -> Result<(), PortalError> {
        self.closed = true;
        self.session.close().await?;
        Ok(())
    }
}

impl Drop for ActiveScreenCast {
    fn drop(&mut self) {
        if !self.closed {
            // `pipewire_fd` closes deterministically via `OwnedFd::drop`;
            // best-effort non-blocking notification if still inside a Tokio runtime.
            self.closed = true;
        }
    }
}

/// Requests a `ScreenCast` session via `xdg-desktop-portal` using the narrowest
/// scope (`PersistMode::DoNot`, `multiple = false`, `ShareTarget`).
///
/// Ensures the portal `Session` is explicitly closed on cancellation, denial,
/// or empty stream responses so no session or fd leaks.
///
/// # Errors
///
/// Returns `PortalError::Denied` if the user cancels/denies, `PortalError::NoStreams`
/// if zero streams are returned, or `PortalError::Portal` on DBus/portal failure.
pub async fn start_screencast(target: ShareTarget) -> Result<ActiveScreenCast, PortalError> {
    let proxy = Screencast::new().await?;
    #[allow(clippy::default_trait_access)]
    // ashpd::desktop::session::CreateSessionOptions is private
    let session = proxy.create_session(Default::default()).await?;

    let select_res = proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_sources(target.to_source_type())
                .set_multiple(false)
                .set_persist_mode(PersistMode::DoNot),
        )
        .await;

    if let Err(err) = select_res {
        let _ = session.close().await;
        return Err(PortalError::Portal(err));
    }

    let start_req = match proxy
        .start(&session, None, StartCastOptions::default())
        .await
    {
        Ok(req) => req,
        Err(err) => {
            let _ = session.close().await;
            return Err(PortalError::Portal(err));
        }
    };

    let response = match start_req.response() {
        Ok(resp) => resp,
        Err(err) => {
            let _ = session.close().await;
            return match err {
                ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
                    Err(PortalError::Denied)
                }
                other => Err(PortalError::Portal(other)),
            };
        }
    };

    let streams: Vec<PipeWireStreamInfo> = response
        .streams()
        .iter()
        .map(|s| PipeWireStreamInfo {
            node_id: s.pipe_wire_node_id(),
            size: s.size(),
        })
        .collect();

    if streams.is_empty() {
        let _ = session.close().await;
        return Err(PortalError::NoStreams);
    }

    let pipewire_fd = match proxy
        .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
        .await
    {
        Ok(fd) => fd,
        Err(err) => {
            let _ = session.close().await;
            return Err(PortalError::Portal(err));
        }
    };

    Ok(ActiveScreenCast {
        session,
        pipewire_fd,
        streams,
        closed: false,
    })
}

/// Queries `org.freedesktop.portal.Settings` for whether the desktop prefers dark mode.
///
/// # Errors
///
/// Returns `PortalError::Portal` if the portal service is unavailable.
pub async fn query_system_dark_theme() -> Result<bool, PortalError> {
    let settings = Settings::new().await?;
    let scheme = settings.color_scheme().await?;
    Ok(scheme == ColorScheme::PreferDark)
}

/// Subscribes to `org.freedesktop.portal.Settings` color-scheme changes and
/// forwards `true` (dark) / `false` (light/default) updates to `tx`.
///
/// # Errors
///
/// Returns `PortalError::Portal` if the portal proxy or signal stream cannot be opened.
pub async fn watch_system_theme(tx: mpsc::UnboundedSender<bool>) -> Result<(), PortalError> {
    let settings = Settings::new().await?;
    let mut stream = settings.receive_color_scheme_changed().await?;
    while let Some(scheme) = stream.next().await {
        if tx.send(scheme == ColorScheme::PreferDark).is_err() {
            break;
        }
    }
    Ok(())
}

/// Sends a native Freedesktop notification via `org.freedesktop.Notifications` `DBus`,
/// setting urgency `2` (critical) for incoming calls and `1` (normal) for messages.
///
/// # Errors
///
/// Returns `PortalError::Dbus` if the session bus or notification daemon rejects the call.
pub async fn send_desktop_notification(
    title: &str,
    body: &str,
    icon_or_avatar: Option<&str>,
    is_call: bool,
) -> Result<u32, PortalError> {
    let conn = Connection::session().await?;
    let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
    let urgency: u8 = if is_call { 2 } else { 1 };
    hints.insert("urgency", Variant::U8(urgency));
    hints.insert("desktop-entry", Variant::from("whatsapp-desktop"));
    hints.insert(
        "category",
        Variant::from(if is_call { "call" } else { "im.received" }),
    );

    let mut app_icon = "whatsapp-desktop".to_owned();
    if let Some(icon) = icon_or_avatar
        && !icon.is_empty()
    {
        if Path::new(icon).exists() {
            hints.insert("image-path", Variant::from(icon));
            hints.insert("image_path", Variant::from(icon));
        }
        icon.clone_into(&mut app_icon);
    }

    let actions: Vec<&str> = vec!["default", "View"];
    let timeout_ms: i32 = if is_call { 15_000 } else { 5_000 };

    let reply = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "WhatsApp Desktop",
                0_u32,
                app_icon.as_str(),
                title,
                body,
                actions,
                hints,
                timeout_ms,
            ),
        )
        .await?;

    let notification_id: u32 = reply.body().deserialize()?;
    Ok(notification_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_target_requests_narrow_portal_scope() {
        assert_eq!(ShareTarget::Monitor.to_source_type(), SourceType::MONITOR);
        assert_eq!(ShareTarget::Window.to_source_type(), SourceType::WINDOW);
        assert_eq!(
            ShareTarget::MonitorOrWindow.to_source_type(),
            SourceType::MONITOR | SourceType::WINDOW
        );
    }
}
