//! Linux desktop environment detection, display server detection, notification
//! parsing, and `WhatsApp` title unread-counter extraction.

use std::env;

/// Supported Linux desktop environments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopEnvironment {
    Unknown,
    Gnome,
    Kde,
    Xfce,
    Mate,
    Cinnamon,
    Unity,
    Lxde,
    Lxqt,
    Budgie,
    Sway,
    Hyprland,
    Cosmic,
}

impl DesktopEnvironment {
    /// Returns the human-readable desktop name matching `SystemIntegration::getDesktopEnvironmentName`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Gnome => "GNOME",
            Self::Kde => "KDE",
            Self::Xfce => "XFCE",
            Self::Mate => "MATE",
            Self::Cinnamon => "Cinnamon",
            Self::Unity => "Unity",
            Self::Lxde => "LXDE",
            Self::Lxqt => "LXQt",
            Self::Budgie => "Budgie",
            Self::Sway => "Sway",
            Self::Hyprland => "Hyprland",
            Self::Cosmic => "COSMIC",
        }
    }
}

/// Active Linux display server protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayServer {
    X11,
    Wayland,
    Unknown,
}

impl DisplayServer {
    /// Returns the display server name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X11 => "X11",
            Self::Wayland => "Wayland",
            Self::Unknown => "Unknown",
        }
    }
}

/// Snapshot of desktop environment and display server metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemEnvInfo {
    /// Detected desktop environment.
    pub desktop: DesktopEnvironment,
    /// Detected display server.
    pub display_server: DisplayServer,
}

impl SystemEnvInfo {
    /// Detects environment from live `std::env` variables.
    #[must_use]
    pub fn detect() -> Self {
        let xdg_current = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let desktop_session = env::var("DESKTOP_SESSION").unwrap_or_default();
        let gnome_id = env::var("GNOME_DESKTOP_SESSION_ID").unwrap_or_default();
        let kde_full = env::var("KDE_FULL_SESSION").unwrap_or_default();
        let wayland_display = env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let x11_display = env::var("DISPLAY").unwrap_or_default();
        let xdg_session_type = env::var("XDG_SESSION_TYPE").unwrap_or_default();

        Self::detect_from_values(
            &xdg_current,
            &desktop_session,
            &gnome_id,
            &kde_full,
            &wayland_display,
            &x11_display,
            &xdg_session_type,
        )
    }

    /// Pure deterministic detection from supplied environment variable values.
    #[must_use]
    pub fn detect_from_values(
        xdg_current_desktop: &str,
        desktop_session: &str,
        gnome_id: &str,
        kde_full: &str,
        wayland_display: &str,
        x11_display: &str,
        xdg_session_type: &str,
    ) -> Self {
        let desktop = classify_desktop(xdg_current_desktop, desktop_session, gnome_id, kde_full);
        let display_server =
            if !wayland_display.is_empty() || xdg_session_type.eq_ignore_ascii_case("wayland") {
                DisplayServer::Wayland
            } else if !x11_display.is_empty() || xdg_session_type.eq_ignore_ascii_case("x11") {
                DisplayServer::X11
            } else {
                DisplayServer::Unknown
            };

        Self {
            desktop,
            display_server,
        }
    }
}

fn classify_desktop(
    xdg_current: &str,
    desktop_session: &str,
    gnome_id: &str,
    kde_full: &str,
) -> DesktopEnvironment {
    let cur = xdg_current.to_ascii_lowercase();
    let ses = desktop_session.to_ascii_lowercase();

    for haystack in [&cur, &ses] {
        if haystack.contains("cosmic") {
            return DesktopEnvironment::Cosmic;
        }
        if haystack.contains("gnome") {
            return DesktopEnvironment::Gnome;
        }
        if haystack.contains("kde") || haystack.contains("plasma") {
            return DesktopEnvironment::Kde;
        }
        if haystack.contains("xfce") {
            return DesktopEnvironment::Xfce;
        }
        if haystack.contains("mate") {
            return DesktopEnvironment::Mate;
        }
        if haystack.contains("cinnamon") {
            return DesktopEnvironment::Cinnamon;
        }
        if haystack.contains("unity") {
            return DesktopEnvironment::Unity;
        }
        if haystack.contains("lxqt") {
            return DesktopEnvironment::Lxqt;
        }
        if haystack.contains("lxde") {
            return DesktopEnvironment::Lxde;
        }
        if haystack.contains("budgie") {
            return DesktopEnvironment::Budgie;
        }
        if haystack.contains("sway") {
            return DesktopEnvironment::Sway;
        }
        if haystack.contains("hyprland") {
            return DesktopEnvironment::Hyprland;
        }
    }

    if !gnome_id.is_empty() {
        return DesktopEnvironment::Gnome;
    }
    if !kde_full.is_empty() {
        return DesktopEnvironment::Kde;
    }
    DesktopEnvironment::Unknown
}

/// Parses an unread message count from `WhatsApp` Web's page title (e.g. `"(3) WhatsApp"`).
#[must_use]
pub fn parse_unread_count_from_title(title: &str) -> u32 {
    let Some(after_open) = title.split('(').nth(1) else {
        return 0;
    };
    let Some(inside) = after_open.split(')').next() else {
        return 0;
    };
    inside.trim().parse::<u32>().unwrap_or(0)
}

/// Classifies an HTML5 notification title/body pair to detect incoming voice/video calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationKind {
    /// Standard chat message notification.
    Message,
    /// Incoming call notification with extracted caller name and video flag.
    IncomingCall { caller_name: String, is_video: bool },
}

/// Strips dangerous markup characters and clamps length before displaying desktop notifications.
#[must_use]
pub fn sanitize_notification_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .take(max_chars)
        .filter(|&c| !matches!(c, '<' | '>' | '&' | '"' | '\''))
        .collect()
}

/// Classifies a notification as either a standard message or an incoming call.
#[must_use]
pub fn classify_notification(title: &str, message: &str) -> NotificationKind {
    let clean_title = sanitize_notification_text(title, 200);
    let clean_msg = sanitize_notification_text(message, 500);
    let lower_title = clean_title.to_ascii_lowercase();
    let lower_msg = clean_msg.to_ascii_lowercase();

    let is_voice = lower_title == "incoming voice call" || lower_msg == "incoming voice call";
    let is_video_exact = lower_title == "incoming video call" || lower_msg == "incoming video call";

    let calling_caller = extract_is_calling_caller(&clean_msg);
    if is_voice || is_video_exact || calling_caller.is_some() {
        let is_video =
            is_video_exact || lower_title.contains("video") || lower_msg.contains("video");
        let mut caller_name = if let Some(name) = calling_caller {
            name
        } else if lower_title.contains("call") {
            clean_msg.trim().to_owned()
        } else {
            clean_title.trim().to_owned()
        };
        if caller_name.is_empty() || caller_name.eq_ignore_ascii_case("WhatsApp") {
            "WhatsApp Contact".clone_into(&mut caller_name);
        }
        NotificationKind::IncomingCall {
            caller_name,
            is_video,
        }
    } else {
        NotificationKind::Message
    }
}

fn extract_is_calling_caller(msg: &str) -> Option<String> {
    let lower = msg.to_ascii_lowercase();
    let idx = lower.find(" is calling")?;
    let caller = msg[..idx].trim();
    if caller.is_empty() {
        None
    } else {
        Some(caller.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unread_counts_and_call_notifications() {
        assert_eq!(parse_unread_count_from_title("(12) WhatsApp"), 12);
        assert_eq!(parse_unread_count_from_title("WhatsApp"), 0);
        assert_eq!(
            classify_notification("WhatsApp", "Alice is calling you on WhatsApp"),
            NotificationKind::IncomingCall {
                caller_name: "Alice".into(),
                is_video: false,
            }
        );
    }
}
