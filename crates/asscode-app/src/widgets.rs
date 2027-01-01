//! The small pieces every page is built from.
use anyhow::Result;
use gtk::{glib, prelude::*};

pub fn vertical(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

/// A row that breaks onto more lines in a narrow window.
pub fn horizontal(spacing: i32) -> gtk::Box {
    crate::fit::row(spacing)
}

pub fn margins(widget: &impl IsA<gtk::Widget>, amount: i32) {
    widget.set_margin_top(amount);
    widget.set_margin_bottom(amount);
    widget.set_margin_start(amount);
    widget.set_margin_end(amount);
}

/// Text on the left that wraps; `class` may be empty.
pub fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

pub fn entry(hint: &str) -> gtk::Entry {
    gtk::Entry::builder().hexpand(true).placeholder_text(hint).build()
}

pub fn editor(read_only: bool) -> (gtk::ScrolledWindow, gtk::TextView) {
    let view = gtk::TextView::builder()
        .editable(!read_only)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&view)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(110)
        .build();
    (scroll, view)
}

pub fn edit_text(view: &gtk::TextView) -> String {
    let buffer = view.buffer();
    buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string()
}

pub fn show_notice(label: &gtk::Label, result: Result<String>) {
    if result.is_err() {
        label.add_css_class("error-notice");
    } else {
        label.remove_css_class("error-notice");
    }
    label.set_text(&match result {
        Ok(text) => text,
        Err(error) => format!("{error:#}"),
    });
}

pub fn date(seconds: u64) -> String {
    glib::DateTime::from_unix_local(seconds as i64)
        .ok()
        .and_then(|time| time.format("%b %e, %H:%M").ok())
        .map(|text| text.to_string())
        .unwrap_or_default()
}
