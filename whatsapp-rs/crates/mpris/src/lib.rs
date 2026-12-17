//! MPRIS2 (`org.mpris.MediaPlayer2.whatsapp`) `DBus` media controller implemented
//! with pure-Rust `zbus`.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

use std::sync::{Arc, Mutex};
use thiserror::Error;
use tokio::sync::mpsc;
use zbus::{Connection, interface, object_server::SignalEmitter};

/// `DBus` well-known bus name matching `MprisPlayer` in `mprisplayer.cpp`.
pub const MPRIS_BUS_NAME: &str = "org.mpris.MediaPlayer2.whatsapp";
/// `DBus` object path required by the MPRIS2 specification.
pub const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";

/// Errors returned by `whatsapp-mpris`.
#[derive(Debug, Error)]
pub enum MprisError {
    /// Underlying `zbus` connection or registration error.
    #[error("DBus MPRIS2 error: {0}")]
    Dbus(#[from] zbus::Error),
}

/// Playback states defined by `org.mpris.MediaPlayer2.Player.PlaybackStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl PlaybackStatus {
    /// Returns the MPRIS2 wire string (`"Playing"`, `"Paused"`, `"Stopped"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

/// Commands invoked by desktop media keys or MPRIS2 clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MprisCommand {
    Raise,
    Quit,
    PlayPause,
    Play,
    Pause,
    Stop,
}

struct MediaPlayer2Root {
    tx: mpsc::UnboundedSender<MprisCommand>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
#[allow(clippy::unused_self)] // Required by zbus #[interface] macro
impl MediaPlayer2Root {
    fn raise(&self) {
        let _ = self.tx.send(MprisCommand::Raise);
    }

    fn quit(&self) {
        let _ = self.tx.send(MprisCommand::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &'static str {
        "WhatsApp Desktop"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct MediaPlayer2Player {
    status: Arc<Mutex<PlaybackStatus>>,
    tx: mpsc::UnboundedSender<MprisCommand>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
#[allow(clippy::unused_self)] // Required by zbus #[interface] macro
impl MediaPlayer2Player {
    fn play_pause(&self) {
        let _ = self.tx.send(MprisCommand::PlayPause);
    }

    fn play(&self) {
        let _ = self.tx.send(MprisCommand::Play);
    }

    fn pause(&self) {
        let _ = self.tx.send(MprisCommand::Pause);
    }

    fn stop(&self) {
        let _ = self.tx.send(MprisCommand::Stop);
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        let guard = self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.as_str().to_owned()
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        false
    }
}

/// Controller managing local playback state and optional live `DBus` MPRIS2 export.
pub struct MprisController {
    status: Arc<Mutex<PlaybackStatus>>,
    connection: Option<Connection>,
}

impl MprisController {
    /// Creates an offline/local `MprisController` without registering on `DBus`.
    #[must_use]
    pub fn offline() -> Self {
        Self {
            status: Arc::new(Mutex::new(PlaybackStatus::Stopped)),
            connection: None,
        }
    }

    /// Connects to the session `DBus` and registers `org.mpris.MediaPlayer2.whatsapp`.
    /// If no session bus is available (e.g. headless CI), returns an offline
    /// controller cleanly rather than failing.
    pub async fn connect_or_offline(tx: mpsc::UnboundedSender<MprisCommand>) -> Self {
        let status = Arc::new(Mutex::new(PlaybackStatus::Stopped));
        let root = MediaPlayer2Root { tx: tx.clone() };
        let player = MediaPlayer2Player {
            status: Arc::clone(&status),
            tx,
        };

        let conn = zbus::connection::Builder::session();

        let connection = conn
            .name(MPRIS_BUS_NAME)
            .serve_at(MPRIS_OBJECT_PATH, root)
            .serve_at(MPRIS_OBJECT_PATH, player)
            .build()
            .await
            .ok();

        Self { status, connection }
    }

    /// Returns whether `DBus` MPRIS2 registration is active.
    #[must_use]
    pub const fn is_dbus_connected(&self) -> bool {
        self.connection.is_some()
    }

    /// Returns the current playback status.
    #[must_use]
    pub fn playback_status(&self) -> PlaybackStatus {
        *self
            .status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Updates playback status and emits `DBus` `PropertiesChanged` when connected.
    ///
    /// # Errors
    ///
    /// Returns `MprisError::Dbus` if emitting the `DBus` property notification fails.
    pub async fn set_playback_status(&self, next: PlaybackStatus) -> Result<(), MprisError> {
        let changed = {
            let mut guard = self
                .status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *guard == next {
                false
            } else {
                *guard = next;
                true
            }
        };

        if changed && let Some(conn) = &self.connection {
            let iface_ref = conn
                .object_server()
                .interface::<_, MediaPlayer2Player>(MPRIS_OBJECT_PATH)
                .await?;
            let ctxt = SignalEmitter::new(conn, MPRIS_OBJECT_PATH)?;
            iface_ref.get().await.playback_status_changed(&ctxt).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mpris_state_transitions_work_offline_and_on_bus() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let controller = MprisController::connect_or_offline(tx).await;
        controller
            .set_playback_status(PlaybackStatus::Playing)
            .await
            .expect("playing");
        assert_eq!(controller.playback_status(), PlaybackStatus::Playing);

        controller
            .set_playback_status(PlaybackStatus::Paused)
            .await
            .expect("paused");
        assert_eq!(controller.playback_status(), PlaybackStatus::Paused);

        controller
            .set_playback_status(PlaybackStatus::Stopped)
            .await
            .expect("stopped");
        assert_eq!(controller.playback_status(), PlaybackStatus::Stopped);
    }
}
