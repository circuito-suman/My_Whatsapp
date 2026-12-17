//! TOML-backed settings persistence via `directories` + `serde`.

use crate::CoreError;
use crate::downloads::default_download_directory;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Theme selection matching `SettingsDialog::getThemeMode()` (`0 = System`, `1 = Dark`, `2 = Light`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum ThemeMode {
    /// Follow desktop portal / system color scheme (`0`).
    System = 0,
    /// Force `WhatsApp` dark theme (`1`, default).
    #[default]
    Dark = 1,
    /// Force `WhatsApp` light theme (`2`).
    Light = 2,
}

impl ThemeMode {
    /// Converts numeric mode (`0`, `1`, `2`) to `ThemeMode`.
    #[must_use]
    pub const fn from_code(code: i32) -> Self {
        match code {
            0 => Self::System,
            2 => Self::Light,
            _ => Self::Dark,
        }
    }

    /// Returns the integer code (`0`, `1`, `2`).
    #[must_use]
    pub const fn as_code(self) -> i32 {
        self as i32
    }
}

/// Persisted main window geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowGeometry {
    /// Window width in pixels.
    pub width: u32,
    /// Window height in pixels.
    pub height: u32,
    /// Window X coordinate (if available).
    pub x: Option<i32>,
    /// Window Y coordinate (if available).
    pub y: Option<i32>,
}

/// Persistent user preferences for `WhatsApp` Desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // Settings flags map 1:1 to UI checkboxes and TOML keys
pub struct AppSettings {
    /// Target directory for downloaded attachments.
    pub download_directory: PathBuf,
    /// Save incoming media directly without prompting.
    pub auto_download: bool,
    /// Start minimized in the system tray.
    pub start_minimized: bool,
    /// Minimize to tray instead of exiting on window close.
    pub close_to_tray: bool,
    /// UI theme mode (`System`, `Dark`, `Light`).
    pub theme_mode: ThemeMode,
    /// Interface zoom factor (`0.5..=2.0`).
    pub zoom_factor: f64,
    /// Enable native desktop notifications.
    pub notifications_enabled: bool,
    /// Show sender name & message preview inside notifications.
    pub show_notification_preview: bool,
    /// Last saved main window geometry.
    pub window_geometry: Option<WindowGeometry>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            download_directory: default_download_directory(),
            auto_download: true,
            start_minimized: false,
            close_to_tray: true,
            theme_mode: ThemeMode::Dark,
            zoom_factor: 1.0,
            notifications_enabled: true,
            show_notification_preview: true,
            window_geometry: None,
        }
    }
}

/// Manages loading and atomic saving of `AppSettings` to a TOML config file.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    /// Creates a store using the standard XDG config location
    /// (`$XDG_CONFIG_HOME/whatsapp-desktop/settings.toml`).
    #[must_use]
    pub fn default_store() -> Self {
        let path = directories::ProjectDirs::from("com", "circuito-suman", "whatsapp-desktop")
            .map_or_else(
                || PathBuf::from("/tmp/whatsapp-desktop/settings.toml"),
                |dirs| dirs.config_dir().join("settings.toml"),
            );
        Self { path }
    }

    /// Creates a store pointing at an explicit TOML file path (useful for tests).
    #[must_use]
    pub const fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    /// Returns the path of the settings file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads settings from disk, returning `AppSettings::default()` if the file
    /// does not exist yet.
    ///
    /// # Errors
    ///
    /// Returns `CoreError::Io` on read failures or `CoreError::SettingsParse` on
    /// malformed TOML.
    pub fn load(&self) -> Result<AppSettings, CoreError> {
        if !self.path.exists() {
            return Ok(AppSettings::default());
        }
        let raw = fs::read_to_string(&self.path).map_err(|source| CoreError::Io {
            path: Some(self.path.clone()),
            source,
        })?;
        let mut settings: AppSettings = toml::from_str(&raw)?;
        settings.zoom_factor = settings.zoom_factor.clamp(0.5, 2.0);
        Ok(settings)
    }

    /// Saves `settings` atomically with `0700` parent directory and `0600` file
    /// permissions.
    ///
    /// # Errors
    ///
    /// Returns `CoreError` if serialization, directory creation, or atomic rename fails.
    pub fn save(&self, settings: &AppSettings) -> Result<(), CoreError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|source| CoreError::Io {
                path: Some(parent.to_path_buf()),
                source,
            })?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|source| {
                CoreError::Io {
                    path: Some(parent.to_path_buf()),
                    source,
                }
            })?;
        }

        let toml_text = toml::to_string_pretty(settings)?;
        let tmp_path = self.path.with_extension("toml.tmp");
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|source| CoreError::Io {
                path: Some(tmp_path.clone()),
                source,
            })?;
        tmp_file
            .write_all(toml_text.as_bytes())
            .map_err(|source| CoreError::Io {
                path: Some(tmp_path.clone()),
                source,
            })?;
        tmp_file.sync_all().map_err(|source| CoreError::Io {
            path: Some(tmp_path.clone()),
            source,
        })?;
        drop(tmp_file);

        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            CoreError::Io {
                path: Some(tmp_path.clone()),
                source,
            }
        })?;
        fs::rename(&tmp_path, &self.path).map_err(|source| CoreError::Io {
            path: Some(self.path.clone()),
            source,
        })?;
        Ok(())
    }
}
