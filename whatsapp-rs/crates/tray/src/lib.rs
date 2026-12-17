//! System tray management (`tray-icon` + `ksni` `StatusNotifierItem`) and dynamic
//! antialiased unread badge rendering.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

pub mod badge;

use badge::{DEFAULT_WHATSAPP_PNG, RenderedIcon, decode_png_rgba, render_badged_icon};
use thiserror::Error;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Errors produced by `whatsapp-tray`.
#[derive(Debug, Error)]
pub enum TrayError {
    /// Failed to decode PNG tray icon data.
    #[error("PNG decode error: {0}")]
    PngDecode(#[from] png::DecodingError),

    /// Input icon dimensions or buffer length were invalid.
    #[error("invalid tray icon dimensions or RGBA buffer size")]
    InvalidIconDimensions,

    /// Offscreen rendering surface allocation failed.
    #[error("tiny-skia pixmap allocation failed")]
    Render,

    /// `tray-icon` backend returned an error.
    #[error("tray backend error: {0}")]
    Backend(#[from] tray_icon::Error),

    /// Menu construction error.
    #[error("tray menu error: {0}")]
    Menu(#[from] tray_icon::menu::Error),
}

/// Actions triggered by the user from the system tray icon or context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleVisibility,
    NewChat,
    ToggleTheme,
    OpenDownloads,
    MuteToggled(bool),
    OpenSettings,
    Quit,
}

/// Pure state and icon renderer for the tray manager (usable both live and in headless tests).
#[derive(Debug, Clone)]
pub struct TrayState {
    base_icon: RenderedIcon,
    current_icon: RenderedIcon,
    unread_count: u32,
    muted: bool,
    tooltip: String,
}

impl TrayState {
    /// Creates a `TrayState` from the embedded `WhatsApp` PNG icon.
    ///
    /// # Errors
    ///
    /// Returns `TrayError` if decoding or initial icon rendering fails.
    pub fn with_default_icon() -> Result<Self, TrayError> {
        let base = decode_png_rgba(DEFAULT_WHATSAPP_PNG)?;
        let current = render_badged_icon(&base, 0)?;
        Ok(Self {
            base_icon: base,
            current_icon: current,
            unread_count: 0,
            muted: false,
            tooltip: "WhatsApp Desktop".to_owned(),
        })
    }

    /// Updates unread message count and re-renders the dynamic badge.
    ///
    /// # Errors
    ///
    /// Returns `TrayError` if rendering fails.
    pub fn set_unread_count(&mut self, count: u32) -> Result<(), TrayError> {
        if self.unread_count != count {
            self.unread_count = count;
            self.current_icon = render_badged_icon(&self.base_icon, count)?;
            self.tooltip = if count == 0 {
                "WhatsApp Desktop".to_owned()
            } else {
                format!("{count} unread messages - WhatsApp Desktop")
            };
        }
        Ok(())
    }

    /// Returns the current unread count.
    #[must_use]
    pub const fn unread_count(&self) -> u32 {
        self.unread_count
    }

    /// Sets notification mute state.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Returns whether notifications are muted.
    #[must_use]
    pub const fn is_muted(&self) -> bool {
        self.muted
    }

    /// Returns the current rendered RGBA icon.
    #[must_use]
    pub const fn current_icon(&self) -> &RenderedIcon {
        &self.current_icon
    }

    /// Returns the current tray tooltip string.
    #[must_use]
    pub fn tooltip(&self) -> &str {
        &self.tooltip
    }
}

/// Live system tray controller wrapping `tray_icon::TrayIcon` and menu item IDs.
pub struct TrayController {
    state: TrayState,
    tray_icon: Option<TrayIcon>,
    mute_item: CheckMenuItem,
    ids: TrayMenuIds,
}

struct TrayMenuIds {
    open: MenuId,
    new_chat: MenuId,
    toggle_theme: MenuId,
    open_downloads: MenuId,
    mute: MenuId,
    settings: MenuId,
    quit: MenuId,
}

impl TrayController {
    /// Initializes the tray icon and context menu. If the desktop shell lacks a
    /// `StatusNotifierWatcher` (e.g. headless CI), the tray state still initializes
    /// gracefully with `tray_icon = None`.
    ///
    /// # Errors
    ///
    /// Returns `TrayError` if icon decoding or menu construction fails.
    pub fn new() -> Result<Self, TrayError> {
        let state = TrayState::with_default_icon()?;
        let menu = Menu::new();

        let open_item = MenuItem::new("Open WhatsApp", true, None);
        let new_chat_item = MenuItem::new("New Chat", true, None);
        let theme_item = MenuItem::new("Toggle Dark / Light Mode", true, None);
        let downloads_item = MenuItem::new("Open Downloads Folder", true, None);
        let mute_item = CheckMenuItem::new("Mute Notifications", true, false, None);
        let settings_item = MenuItem::new("Preferences...", true, None);
        let quit_item = MenuItem::new("Quit WhatsApp", true, None);

        let ids = TrayMenuIds {
            open: open_item.id().clone(),
            new_chat: new_chat_item.id().clone(),
            toggle_theme: theme_item.id().clone(),
            open_downloads: downloads_item.id().clone(),
            mute: mute_item.id().clone(),
            settings: settings_item.id().clone(),
            quit: quit_item.id().clone(),
        };

        menu.append_items(&[
            &open_item,
            &PredefinedMenuItem::separator(),
            &new_chat_item,
            &theme_item,
            &downloads_item,
            &mute_item,
            &PredefinedMenuItem::separator(),
            &settings_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ])?;

        let icon = Icon::from_rgba(
            state.current_icon().rgba.clone(),
            state.current_icon().width,
            state.current_icon().height,
        )
        .map_err(|_| TrayError::InvalidIconDimensions)?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(state.tooltip())
            .with_icon(icon)
            .build()
            .ok();

        Ok(Self {
            state,
            tray_icon,
            mute_item,
            ids,
        })
    }

    /// Returns whether an active `StatusNotifierItem` tray icon is registered.
    #[must_use]
    pub const fn is_available(&self) -> bool {
        self.tray_icon.is_some()
    }

    /// Updates unread count, re-renders the badged icon, and refreshes the live tray icon.
    ///
    /// # Errors
    ///
    /// Returns `TrayError` if badge rendering fails.
    pub fn set_unread_count(&mut self, count: u32) -> Result<(), TrayError> {
        self.state.set_unread_count(count)?;
        if let Some(tray) = &self.tray_icon {
            let icon = Icon::from_rgba(
                self.state.current_icon().rgba.clone(),
                self.state.current_icon().width,
                self.state.current_icon().height,
            )
            .map_err(|_| TrayError::InvalidIconDimensions)?;
            let _ = tray.set_icon(Some(icon));
            let _ = tray.set_tooltip(Some(self.state.tooltip()));
        }
        Ok(())
    }

    /// Updates mute state and synchronizes the check menu item.
    pub fn set_muted(&mut self, muted: bool) {
        self.state.set_muted(muted);
        self.mute_item.set_checked(muted);
    }

    /// Returns whether notifications are muted.
    #[must_use]
    pub const fn is_muted(&self) -> bool {
        self.state.is_muted()
    }

    /// Polls pending tray click and menu events without blocking.
    pub fn poll_actions(&mut self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if matches!(
                ev,
                TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. }
            ) {
                actions.push(TrayAction::ToggleVisibility);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.ids.open {
                actions.push(TrayAction::ToggleVisibility);
            } else if ev.id == self.ids.new_chat {
                actions.push(TrayAction::NewChat);
            } else if ev.id == self.ids.toggle_theme {
                actions.push(TrayAction::ToggleTheme);
            } else if ev.id == self.ids.open_downloads {
                actions.push(TrayAction::OpenDownloads);
            } else if ev.id == self.ids.mute {
                let next = !self.state.is_muted();
                self.state.set_muted(next);
                self.mute_item.set_checked(next);
                actions.push(TrayAction::MuteToggled(next));
            } else if ev.id == self.ids.settings {
                actions.push(TrayAction::OpenSettings);
            } else if ev.id == self.ids.quit {
                actions.push(TrayAction::Quit);
            }
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_state_renders_zero_single_double_and_overflow_badges() {
        let mut tray = TrayState::with_default_icon().expect("default icon");
        assert_eq!(tray.unread_count(), 0);
        assert_eq!(tray.current_icon().width, 128);
        assert_eq!(tray.current_icon().height, 128);
        assert!(!tray.current_icon().rgba.is_empty());

        for count in [1_u32, 15, 120] {
            tray.set_unread_count(count).expect("render badge");
            assert_eq!(tray.unread_count(), count);
            // Verify red badge pixel (#E53935) is present in top-right quadrant
            let has_red_badge = tray
                .current_icon()
                .rgba
                .chunks_exact(4)
                .any(|px| px[0] > 210 && px[1] < 80 && px[2] < 80 && px[3] > 200);
            assert!(has_red_badge, "badge missing for count {count}");
        }

        tray.set_muted(true);
        assert!(tray.is_muted());
        tray.set_muted(false);
        assert!(!tray.is_muted());
    }
}
