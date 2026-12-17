//! Native GTK3 dialogs (`DownloadsDialog`, `SettingsDialog`, `ScreenShareDialog`,
//! `MediaGalleryPanel`, and `CSV` file chooser) mirroring the Qt6 UI dialogs.

use gtk::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use whatsapp_core::csv_export::{ChatMessage, export_csv_to_file};
use whatsapp_core::downloads::DownloadItem;
use whatsapp_core::settings::{AppSettings, ThemeMode};
use whatsapp_portal_share::ShareTarget;

/// Displays the `WhatsApp Downloads` history modal (`Ctrl+J`).
pub fn show_downloads_dialog(download_dir: &std::path::Path, history: &[DownloadItem]) {
    let dialog = gtk::Dialog::with_buttons(
        Some("WhatsApp Downloads"),
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        &[("Close", gtk::ResponseType::Close)],
    );
    dialog.set_default_size(620, 400);

    let content = dialog.content_area();
    content.set_spacing(8);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.set_margin_start(10);
    content.set_margin_end(10);

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let dir_label = gtk::Label::new(Some(&format!("Saving to: {}", download_dir.display())));
    dir_label.set_xalign(0.0);
    dir_label.set_line_wrap(true);
    let open_folder_btn = gtk::Button::with_label("Open Folder");
    let dir_clone = download_dir.to_path_buf();
    open_folder_btn.connect_clicked(move |_| {
        let _ = open::that_detached(&dir_clone);
    });
    top_row.pack_start(&dir_label, true, true, 0);
    top_row.pack_end(&open_folder_btn, false, false, 0);
    content.pack_start(&top_row, false, false, 0);

    let scrolled = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scrolled.set_vexpand(true);
    let list = gtk::ListBox::new();

    for item in history {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.set_margin_top(4);
        row.set_margin_bottom(4);
        row.set_margin_start(6);
        row.set_margin_end(6);

        let name_lbl = gtk::Label::new(Some(&item.file_name));
        name_lbl.set_xalign(0.0);
        #[allow(clippy::cast_precision_loss)]
        let size_text = if item.total_bytes > 0 {
            format!("{:.2} MB", item.total_bytes as f64 / (1024.0 * 1024.0))
        } else {
            "Unknown".to_owned()
        };
        let status_text = if item.is_completed {
            "Completed".to_owned()
        } else if item.is_failed {
            "Failed".to_owned()
        } else {
            format!("{}%", item.progress)
        };
        let meta_lbl = gtk::Label::new(Some(&format!("{size_text} • {status_text}")));

        let open_btn = gtk::Button::with_label("Open");
        let path_clone = item.full_path.clone();
        open_btn.connect_clicked(move |_| {
            if path_clone.exists() {
                let _ = open::that_detached(&path_clone);
            }
        });

        row.pack_start(&name_lbl, true, true, 0);
        row.pack_start(&meta_lbl, false, false, 0);
        row.pack_end(&open_btn, false, false, 0);
        list.add(&row);
    }

    scrolled.add(&list);
    content.pack_start(&scrolled, true, true, 0);
    dialog.show_all();
    dialog.run();
    // SAFETY: `dialog.run()` has returned and no widgets inside `dialog` are borrowed beyond this scope.
    unsafe {
        dialog.destroy();
    }
}

/// Displays the tabbed Preferences dialog and returns `Some(updated)` if the user
/// clicked Save.
pub fn show_settings_dialog(current: &AppSettings) -> Option<AppSettings> {
    let dialog = gtk::Dialog::with_buttons(
        Some("Preferences - WhatsApp Desktop"),
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Save Preferences", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_default_size(500, 360);

    let notebook = gtk::Notebook::new();
    let (general_box, dir_entry, auto_dl, start_min, close_tray) = build_general_tab(current);
    notebook.append_page(&general_box, Some(&gtk::Label::new(Some("General"))));

    let (appearance_box, theme_combo, zoom_combo) = build_appearance_tab(current);
    notebook.append_page(&appearance_box, Some(&gtk::Label::new(Some("Appearance"))));

    let (notif_box, notif_enabled, notif_preview) = build_notifications_tab(current);
    notebook.append_page(&notif_box, Some(&gtk::Label::new(Some("Notifications"))));

    dialog.content_area().pack_start(&notebook, true, true, 0);
    dialog.show_all();

    let result = if dialog.run() == gtk::ResponseType::Accept {
        let mut updated = current.clone();
        let entered_dir = dir_entry.text().trim().to_owned();
        if !entered_dir.is_empty() {
            updated.download_directory = PathBuf::from(entered_dir);
        }
        updated.auto_download = auto_dl.is_active();
        updated.start_minimized = start_min.is_active();
        updated.close_to_tray = close_tray.is_active();
        if let Some(id) = theme_combo.active_id()
            && let Ok(code) = id.parse::<i32>()
        {
            updated.theme_mode = ThemeMode::from_code(code);
        }
        if let Some(id) = zoom_combo.active_id()
            && let Ok(zoom) = id.parse::<f64>()
        {
            updated.zoom_factor = zoom.clamp(0.5, 2.0);
        }
        updated.notifications_enabled = notif_enabled.is_active();
        updated.show_notification_preview = notif_preview.is_active();
        Some(updated)
    } else {
        None
    };

    // SAFETY: `dialog.run()` has returned and no widgets inside `dialog` are borrowed beyond this scope.
    unsafe {
        dialog.destroy();
    }
    result
}

fn build_general_tab(
    current: &AppSettings,
) -> (
    gtk::Box,
    gtk::Entry,
    gtk::CheckButton,
    gtk::CheckButton,
    gtk::CheckButton,
) {
    let general_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    general_box.set_margin_top(12);
    general_box.set_margin_bottom(12);
    general_box.set_margin_start(12);
    general_box.set_margin_end(12);

    let dir_lbl = gtk::Label::new(Some("Media & Attachments Download Folder:"));
    dir_lbl.set_xalign(0.0);
    let dir_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let dir_entry = gtk::Entry::new();
    dir_entry.set_text(&current.download_directory.to_string_lossy());
    let browse_btn = gtk::Button::with_label("Browse...");
    let dir_entry_clone = dir_entry.clone();
    browse_btn.connect_clicked(move |_| {
        let chooser = gtk::FileChooserDialog::with_buttons(
            Some("Select Downloads Directory"),
            None::<&gtk::Window>,
            gtk::FileChooserAction::SelectFolder,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Select", gtk::ResponseType::Accept),
            ],
        );
        if chooser.run() == gtk::ResponseType::Accept
            && let Some(folder) = chooser.filename()
        {
            dir_entry_clone.set_text(&folder.to_string_lossy());
        }
        // SAFETY: `chooser.run()` has returned and no references into `chooser` outlive this block.
        unsafe {
            chooser.destroy();
        }
    });
    dir_row.pack_start(&dir_entry, true, true, 0);
    dir_row.pack_end(&browse_btn, false, false, 0);

    let auto_dl = gtk::CheckButton::with_label(
        "Automatically save incoming media to download folder without prompting",
    );
    auto_dl.set_active(current.auto_download);
    let start_min = gtk::CheckButton::with_label("Start application minimized to system tray");
    start_min.set_active(current.start_minimized);
    let close_tray =
        gtk::CheckButton::with_label("Closing window minimizes to system tray instead of exiting");
    close_tray.set_active(current.close_to_tray);

    general_box.pack_start(&dir_lbl, false, false, 0);
    general_box.pack_start(&dir_row, false, false, 0);
    general_box.pack_start(&auto_dl, false, false, 0);
    general_box.pack_start(&start_min, false, false, 0);
    general_box.pack_start(&close_tray, false, false, 0);
    (general_box, dir_entry, auto_dl, start_min, close_tray)
}

fn build_appearance_tab(current: &AppSettings) -> (gtk::Box, gtk::ComboBoxText, gtk::ComboBoxText) {
    let appearance_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    appearance_box.set_margin_top(12);
    appearance_box.set_margin_bottom(12);
    appearance_box.set_margin_start(12);
    appearance_box.set_margin_end(12);

    let theme_combo = gtk::ComboBoxText::new();
    theme_combo.append(Some("0"), "Follow Desktop System Theme");
    theme_combo.append(Some("1"), "Dark Theme");
    theme_combo.append(Some("2"), "Light Theme");
    theme_combo.set_active_id(Some(&current.theme_mode.as_code().to_string()));

    let zoom_combo = gtk::ComboBoxText::new();
    for (id, lbl) in [
        ("0.8", "80%"),
        ("0.9", "90%"),
        ("1.0", "100% (Default)"),
        ("1.1", "110%"),
        ("1.25", "125%"),
        ("1.5", "150%"),
    ] {
        zoom_combo.append(Some(id), lbl);
    }
    let formatted_zoom = format!("{:.2}", current.zoom_factor);
    let trimmed_zoom = formatted_zoom.trim_end_matches('0').trim_end_matches('.');
    zoom_combo.set_active_id(Some(trimmed_zoom));
    if zoom_combo.active_id().is_none() {
        zoom_combo.set_active_id(Some("1.0"));
    }

    appearance_box.pack_start(
        &gtk::Label::new(Some("Application Theme:")),
        false,
        false,
        0,
    );
    appearance_box.pack_start(&theme_combo, false, false, 0);
    appearance_box.pack_start(&gtk::Label::new(Some("Interface Zoom:")), false, false, 0);
    appearance_box.pack_start(&zoom_combo, false, false, 0);
    (appearance_box, theme_combo, zoom_combo)
}

fn build_notifications_tab(
    current: &AppSettings,
) -> (gtk::Box, gtk::CheckButton, gtk::CheckButton) {
    let notif_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    notif_box.set_margin_top(12);
    notif_box.set_margin_bottom(12);
    notif_box.set_margin_start(12);
    notif_box.set_margin_end(12);

    let notif_enabled =
        gtk::CheckButton::with_label("Enable native desktop notifications for messages and calls");
    notif_enabled.set_active(current.notifications_enabled);
    let notif_preview =
        gtk::CheckButton::with_label("Show message preview and sender name in notifications");
    notif_preview.set_active(current.show_notification_preview);
    notif_box.pack_start(&notif_enabled, false, false, 0);
    notif_box.pack_start(&notif_preview, false, false, 0);
    (notif_box, notif_enabled, notif_preview)
}

/// Prompts the user for Monitor vs Application Window screen-share scope.
pub fn show_screen_share_picker() -> Option<ShareTarget> {
    let dialog = gtk::Dialog::with_buttons(
        Some("Share Screen - WhatsApp Desktop"),
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Share", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_default_size(420, 220);

    let notebook = gtk::Notebook::new();
    let screen_lbl = gtk::Label::new(Some(
        "Share an entire physical monitor via xdg-desktop-portal (PipeWire).",
    ));
    screen_lbl.set_line_wrap(true);
    let win_lbl = gtk::Label::new(Some(
        "Share an individual application window via xdg-desktop-portal (PipeWire).",
    ));
    win_lbl.set_line_wrap(true);

    notebook.append_page(&screen_lbl, Some(&gtk::Label::new(Some("Entire Screen"))));
    notebook.append_page(&win_lbl, Some(&gtk::Label::new(Some("Application Window"))));
    dialog.content_area().pack_start(&notebook, true, true, 8);
    dialog.show_all();

    let choice = if dialog.run() == gtk::ResponseType::Accept {
        if notebook.current_page() == Some(1) {
            Some(ShareTarget::Window)
        } else {
            Some(ShareTarget::Monitor)
        }
    } else {
        None
    };
    // SAFETY: `dialog.run()` has returned and no widgets inside `dialog` are borrowed beyond this scope.
    unsafe {
        dialog.destroy();
    }
    choice
}

/// Prompts for a destination CSV path and writes CWE-1236 sanitized messages.
pub fn save_exported_chat_csv(messages: &[ChatMessage]) {
    if messages.is_empty() {
        return;
    }
    let chooser = gtk::FileChooserDialog::with_buttons(
        Some("Save Chat History"),
        None::<&gtk::Window>,
        gtk::FileChooserAction::Save,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Save", gtk::ResponseType::Accept),
        ],
    );
    chooser.set_current_name("WhatsApp_Chat.csv");
    if chooser.run() == gtk::ResponseType::Accept
        && let Some(path) = chooser.filename()
    {
        let _ = export_csv_to_file(&path, messages);
    }
    // SAFETY: `chooser.run()` has returned and no references into `chooser` outlive this block.
    unsafe {
        chooser.destroy();
    }
}

/// Side-docked GTK3 Media Gallery panel matching `mediagallery.cpp`.
pub struct MediaGalleryPanel {
    pub container: gtk::Box,
    list_box: gtk::ListBox,
    urls: Rc<RefCell<Vec<String>>>,
}

impl MediaGalleryPanel {
    /// Builds the collapsible right-hand media gallery panel.
    pub fn new<F>(on_scan: F) -> Self
    where
        F: Fn() + 'static,
    {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
        container.set_size_request(260, -1);
        container.set_margin_top(6);
        container.set_margin_bottom(6);
        container.set_margin_start(6);
        container.set_margin_end(6);

        let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let scan_btn = gtk::Button::with_label("Scan Media");
        let open_btn = gtk::Button::with_label("Open Selected");
        btn_row.pack_start(&scan_btn, true, true, 0);
        btn_row.pack_start(&open_btn, true, true, 0);

        let scrolled = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scrolled.set_vexpand(true);
        let list_box = gtk::ListBox::new();
        scrolled.add(&list_box);

        container.pack_start(&btn_row, false, false, 0);
        container.pack_start(&scrolled, true, true, 0);

        scan_btn.connect_clicked(move |_| on_scan());

        let urls: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let list_clone = list_box.clone();
        let urls_clone = Rc::clone(&urls);
        open_btn.connect_clicked(move |_| {
            if let Some(row) = list_clone.selected_row()
                && let Ok(idx) = usize::try_from(row.index())
                && let Some(url) = urls_clone.borrow().get(idx)
            {
                let _ = open::that_detached(url);
            }
        });

        Self {
            container,
            list_box,
            urls,
        }
    }

    /// Replaces the gallery entries with newly scanned media URLs.
    pub fn set_items(&self, new_urls: &[String]) {
        for child in self.list_box.children() {
            self.list_box.remove(&child);
        }
        (*self.urls.borrow_mut()).clone_from(&new_urls.to_vec());
        if new_urls.is_empty() {
            let lbl = gtk::Label::new(Some("No media found in view"));
            lbl.set_sensitive(false);
            self.list_box.add(&lbl);
        } else {
            for (idx, u) in new_urls.iter().enumerate() {
                let text = format!("Media Item ({})", idx + 1);
                let lbl = gtk::Label::new(Some(&text));
                lbl.set_xalign(0.0);
                lbl.set_tooltip_text(Some(u));
                self.list_box.add(&lbl);
            }
        }
        self.list_box.show_all();
    }
}
