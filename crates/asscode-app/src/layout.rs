use anyhow::Result;
use gtk::gdk;
use gtk::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// Let the compositor blur what shows through the theme's workspace background.
/// Older GTK parsers reject backdrop-filter. Leave their default styling intact.
pub fn request_workspace_blur(window: &gtk::ApplicationWindow, display: &gdk::Display) {
    use gtk::prelude::WidgetExt;
    if gtk::check_version(4, 24, 0).is_some() {
        return;
    }
    window.add_css_class("asscode-workspace");
    let provider = gtk::CssProvider::new();
    provider.load_from_data("window.asscode-workspace { backdrop-filter: blur(16px); }");
    gtk::style_context_add_provider_for_display(display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let display = display.clone();
    window.connect_destroy(move |_| gtk::style_context_remove_provider_for_display(&display, &provider));
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Layout {
    pub side_panel_hidden: bool,
    pub pause_chat_follow: bool,
    pub quit_shortcut: Option<String>,
    /// Text size in percent of the desktop's font; None is 100.
    pub text_size: Option<u16>,
    /// The message box's height in pixels as the owner dragged it; None is the normal one.
    pub chat_input_height: Option<i32>,
}

impl Layout {
    pub fn load(root: &Path) -> Result<Self> {
        match fs::read(root.join("desktop-layout.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = root.join("desktop-layout.json");
        let temp = root.join(format!(".desktop-layout-{}.json", std::process::id()));
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        let result = (|| -> Result<()> {
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            file.sync_all()?;
            fs::rename(&temp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

/// Icons AssCode needs even when the desktop's icon theme lacks them (some themes have no `pan-down-symbolic`,
/// which leaves every dropdown without its arrow, or no `pan-end-symbolic` for closed rows, and do not fall back to hicolor for the app's own icon). GTK uses
/// these only when the theme has no icon of that name.
const FALLBACK_ICONS: [(&str, &str); 4] = [
    (
        "pan-down-symbolic.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#2e3436" d="M3.5 6h9L8 11z"/></svg>"##,
    ),
    (
        "pan-end-symbolic.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#2e3436" d="M6 3.5v9L11 8z"/></svg>"##,
    ),
    // The Usage page: a ring like the plan rings below it.
    (
        "asscode-usage-symbolic.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#2e3436" opacity=".35" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 2a5 5 0 1 1 0 10A5 5 0 0 1 8 3z"/><path fill="#2e3436" d="M8 1v2a5 5 0 1 1-5 5H1a7 7 0 1 0 7-7z"/></svg>"##,
    ),
    ("org.asscode.Desktop.svg", include_str!("../assets/asscode.svg")),
];

/// Some themes, and the gtk.css a desktop writes for its own theme, draw no arrow on rows that open and on drop-down
/// lists. Without them nothing shows that a row opens, so these few parts are set above the user's gtk.css. So are the
/// rail's buttons: squares as high as the theme's buttons are (34 px).
pub fn repair_theme(display: &gdk::Display) {
    let parts = gtk::CssProvider::new();
    parts.load_from_data(
        "expander { -gtk-icon-source: -gtk-icontheme(\"pan-end-symbolic\"); }
         expander:checked { -gtk-icon-source: -gtk-icontheme(\"pan-down-symbolic\"); }
         expander, dropdown arrow { -gtk-icon-size: 16px; min-width: 16px; min-height: 16px; opacity: 1; }
         dropdown arrow { -gtk-icon-source: -gtk-icontheme(\"pan-down-symbolic\"); }
         .rail button.rail-item { min-width: 34px; min-height: 34px; padding: 0; margin: 0; border-width: 0; }
         #chat-hint { padding: 4px 12px; }",
    );
    gtk::style_context_add_provider_for_display(display, &parts, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
}

/// Labels wrap when the window is narrower than their text, and a long word breaks across lines (owner, 30 December
/// 2026: the window could not be tiled narrower, one unwrapped label needed 440 px). A label cut with "..." keeps its
/// cut. Without this, the window's smallest width is the width of the longest label on every page.
/// A button's own text is cut with "..." instead: wrapped, it broke into a column of syllables. Lists that drop down are
/// left alone.
pub fn wrap_labels(root: &gtk::Widget) {
    if root.is::<gtk::Popover>() {
        return;
    }
    if let Some(label) = root.downcast_ref::<gtk::Label>() {
        if label.ancestor(gtk::Button::static_type()).is_some() {
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_wrap(false);
        }
        if label.ellipsize() == gtk::pango::EllipsizeMode::None {
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        wrap_labels(&widget);
        child = widget.next_sibling();
    }
}

pub fn install_fallback_icons(display: &gdk::Display) {
    let dir = gtk::glib::user_cache_dir().join("asscode/icons");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, svg) in FALLBACK_ICONS {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(svg) {
            let _ = std::fs::write(&path, svg);
        }
    }
    gtk::IconTheme::for_display(display).add_search_path(&dir);
}

#[test]
fn sidebar_visibility_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!Layout::load(dir.path()).unwrap().side_panel_hidden);
    Layout { side_panel_hidden: true, ..Default::default() }.save(dir.path()).unwrap();
    assert!(Layout::load(dir.path()).unwrap().side_panel_hidden);
}

#[test]
fn text_size_survives_restart_and_old_files_still_load() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("desktop-layout.json"), br#"{"side_panel_hidden": true}"#).unwrap();
    assert_eq!(Layout::load(dir.path()).unwrap().text_size, None);
    Layout { text_size: Some(160), chat_input_height: Some(240), ..Default::default() }.save(dir.path()).unwrap();
    assert_eq!(Layout::load(dir.path()).unwrap().text_size, Some(160));
    assert_eq!(Layout::load(dir.path()).unwrap().chat_input_height, Some(240));
}
