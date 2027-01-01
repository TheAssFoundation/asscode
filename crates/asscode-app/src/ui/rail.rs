//! The narrow icon rail on the left: a button per page, the supervisor's button and the plan rings.
use crate::{
    backend::*,
    widgets::{label, margins, vertical},
};
use gtk::{glib, prelude::*};

pub(super) struct Item {
    pub(super) button: gtk::ToggleButton,
    pub(super) page: i32,
    pub(super) name: &'static str,
}

pub(super) struct Rail {
    pub(super) root: gtk::Box,
    side: gtk::Box,
    pub(super) items: Vec<Item>,
    /// The supervisor's state in words (hidden; tests read it).
    pub(super) service_state: gtk::Label,
    pub(super) service: gtk::Button,
    pub(super) provider_summary: gtk::Label,
    pub(super) meters: gtk::Box,
}

impl Rail {
    /// The button that opens `page`.
    pub(super) fn button(&self, page: i32) -> Option<gtk::ToggleButton> {
        self.items.iter().find(|item| item.page == page).map(|item| item.button.clone())
    }

    /// A short window: the rail closes up before it has to scroll.
    pub(super) fn fit(&self) -> impl Fn(bool) + use<> {
        let (side, rail_rings) = (self.side.clone(), self.meters.clone());
        move |short| {
            side.set_spacing(if short { 2 } else { 8 });
            side.set_margin_top(if short { 2 } else { 6 });
            side.set_margin_bottom(if short { 2 } else { 6 });
            rail_rings.set_spacing(if short { 2 } else { 6 });
            rail_rings.set_margin_top(if short { 2 } else { 6 });
        }
    }
}

pub(super) fn build() -> Rail {
    // A permanent narrow icon rail: every nav item is a square icon button with its name as a tooltip. It is as wide as
    // its buttons, and scrolls in a window shorter than itself.
    let sidebar = vertical(0);
    sidebar.add_css_class("sidebar");
    sidebar.add_css_class("rail");
    let side = vertical(8);
    margins(&side, 6);
    side.set_hexpand(false);
    let rail_scroll = crate::fit::page(&side);
    rail_scroll.set_hexpand(false);
    sidebar.append(&rail_scroll);
    // The logo is a picture only; the side panel is no longer hidden or shown.
    let rail_logo = gtk::Image::from_paintable(Some(
        &gtk::gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!("../../assets/asscode-128.png")))
            .expect("the built-in logo is a valid PNG"),
    ));
    rail_logo.set_pixel_size(30);
    rail_logo.set_widget_name("rail-logo");
    rail_logo.set_tooltip_text(Some("AssCode"));
    side.append(&rail_logo);
    let mut items: Vec<Item> = Vec::new();
    for (page, name, icon) in [
        (PAGE_CHAT, "Chat", "chat-message-new-symbolic"),
        (PAGE_QUEUE, "Work queue", "view-list-symbolic"),
        (PAGE_REVIEW, "Review", "document-edit-symbolic"),
        (PAGE_HISTORY, "History", "document-open-recent-symbolic"),
        (1, "Handoffs", "emblem-shared-symbolic"),
        (2, "Approvals", "emblem-default-symbolic"),
        (3, "Folders", "folder-symbolic"),
        (PAGE_GITHUB, "GitHub", "applications-internet-symbolic"),
        (PAGE_MEMORY, "Memory", "accessories-dictionary-symbolic"),
        (PAGE_FAILURES, "Failures", "dialog-warning-symbolic"),
        (PAGE_USAGE, "Usage", "asscode-usage-symbolic"),
        (PAGE_SETTINGS, "Settings", "emblem-system-symbolic"),
    ] {
        let button = gtk::ToggleButton::new();
        button.set_child(Some(&gtk::Image::from_icon_name(icon)));
        button.set_tooltip_text(Some(name));
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        button.add_css_class("rail-item");
        button.set_halign(gtk::Align::Center);
        button.set_widget_name(&format!("nav-{page}"));
        if let Some(first) = items.first() {
            button.set_group(Some(&first.button));
        }
        side.append(&button);
        items.push(Item { button, page, name });
    }
    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    side.append(&spacer);
    // The rail has no room for text: the supervisor state and provider summary are kept as hidden labels (tests and
    // the Settings page read them); the button shows the state as its icon and tooltip.
    let service_state = label("Supervisor stopped", "muted");
    service_state.set_visible(false);
    let service = gtk::Button::from_icon_name("media-playback-start-symbolic");
    service.set_tooltip_text(Some("Start supervisor"));
    service.add_css_class("rail-item");
    service.set_halign(gtk::Align::Center);
    side.append(&service);
    let provider_summary = label("Finding providers…", "muted");
    provider_summary.set_widget_name("provider-summary");
    provider_summary.set_visible(false);
    side.append(&provider_summary);
    let side_meters = vertical(6);
    side_meters.set_widget_name("side-meters");
    side_meters.set_margin_top(6);
    side.append(&side_meters);
    // A click on the side panel's plan rings opens the Usage page, which has the details (reset times, notes).
    if let Some(usage_nav) = items.iter().find(|item| item.page == PAGE_USAGE).map(|item| item.button.clone()) {
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| usage_nav.set_active(true));
        side_meters.add_controller(click);
        side_meters.set_cursor_from_name(Some("pointer"));
    }
    Rail { root: sidebar, side, items, service_state, service, provider_summary, meters: side_meters }
}

/// One plan limit as a round gauge. In the rail (`wide` false) the ring alone: its tooltip says whose it is, the share left
/// and the reset time. On the Usage page those stand beside it.
fn meter_row(meter: &asscode_providers::admission::Meter, wide: bool) -> gtk::Widget {
    let name = format!("{} · {}", meter.name, meter.window);
    let left = meter.remaining.map_or_else(|| "no figure".to_string(), |left| format!("{left:.0}% left"));
    let says = [name.as_str(), &left, &meter.note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    if !wide {
        let ring = crate::ring::ring(24, meter.remaining, &says);
        crate::ring::tip_above(&ring, &says);
        return ring.upcast();
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&crate::ring::ring(36, meter.remaining, &says));
    let text = vertical(2);
    text.set_hexpand(true);
    text.append(&label(&name, "meter-name"));
    text.append(&label(
        &[left.as_str(), &meter.note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  •  "),
        "muted",
    ));
    row.append(&text);
    row.upcast()
}

pub(super) fn fill_meters(target: &gtk::Box, meters: &[asscode_providers::admission::Meter], wide: bool) {
    while let Some(child) = target.first_child() {
        target.remove(&child);
    }
    for meter in meters {
        target.append(&meter_row(meter, wide));
    }
}
