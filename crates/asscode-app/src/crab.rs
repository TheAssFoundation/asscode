//! The crab that comes when Claude is chosen. The owner's Claude Code mod "crab-welcome", drawn by Claude: the same pixels,
//! the same three snaps of the claws at the same pace, then he sits still.
use gtk::{cairo, glib, prelude::*};
use std::{cell::Cell, rc::Rc, time::Duration};

const SNAPS: u32 = 3;
const FRAME: Duration = Duration::from_millis(220);
/// Size of one of his pixels.
const PIXEL: i32 = 3;

// The left half; the right half is its mirror image. `.` nothing, r shell, h shine, d dark shell, w eye, k pupil.
const OPEN: [&str; 6] =
    [".rr...rr......", "rrr....rr.www.", "rrr...rrr.wkw.", "rrrr.rrrr.www.", ".rrrrrrr...r..", "..rrrrr....r.."];
const SHUT: [&str; 6] =
    ["..............", "..rrddrr..www.", ".rrrddrrr.wkw.", "rrrrddrrr.www.", ".rrrrrrr...r..", "..rrrrr....r.."];
const BODY: [&str; 8] = [
    "..rr....hhrrrr",
    "...rr..hrrrrrr",
    "....rrrrrrrdrr",
    ".......rrrrrdd",
    ".....rrrrrrrrr",
    "....rr.rrrrrrr",
    "...rr.rr.dddd.",
    "......r.......",
];

fn colour(pixel: u8) -> Option<u32> {
    Some(match pixel {
        b'r' => 0xe5383b,
        b'h' => 0xff7b6b,
        b'd' => 0x8f1d2c,
        b'w' => 0xffffff,
        b'k' => 0x14141c,
        _ => return None,
    })
}

fn draw(pen: &cairo::Context, shut: bool) {
    pen.set_antialias(cairo::Antialias::None);
    let size = f64::from(PIXEL);
    for (y, half) in if shut { SHUT } else { OPEN }.iter().chain(&BODY).enumerate() {
        for (x, pixel) in half.bytes().chain(half.bytes().rev()).enumerate() {
            let Some(rgb) = colour(pixel) else { continue };
            let part = |shift: u32| f64::from(rgb >> shift & 0xff) / 255.;
            pen.set_source_rgb(part(16), part(8), part(0));
            pen.rectangle(x as f64 * size, y as f64 * size, size, size);
            let _ = pen.fill();
        }
    }
}

/// A crab for the row of `pick`: there while `claude` says that the chosen entry is Claude.
pub fn beside(pick: &gtk::DropDown, claude: impl Fn(u32) -> bool + 'static) -> gtk::DrawingArea {
    let crab = gtk::DrawingArea::builder()
        .content_width(2 * OPEN[0].len() as i32 * PIXEL)
        .content_height((OPEN.len() + BODY.len()) as i32 * PIXEL)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .can_target(false)
        .visible(false)
        .build();
    crab.set_draw_func(|crab, pen, _, _| draw(pen, crab.has_css_class("shut")));
    // Snaps waiting until he can be seen: the choice can be made while another page is open.
    let waiting = Rc::new(Cell::new(false));
    let due = Rc::clone(&waiting);
    crab.connect_map(move |crab| {
        if due.take() && crab.settings().is_gtk_enable_animations() {
            snap(crab);
        }
    });
    let (claude, shown) = (Rc::new(claude), crab.downgrade());
    pick.connect_selected_notify(move |pick| {
        // A list that is filled in again loses its choice for a moment: look when it has settled.
        let (pick, crab, claude, waiting) = (pick.downgrade(), shown.clone(), Rc::clone(&claude), Rc::clone(&waiting));
        glib::idle_add_local_once(move || {
            let (Some(pick), Some(crab)) = (pick.upgrade(), crab.upgrade()) else { return };
            let here = claude(pick.selected());
            if here != crab.is_visible() {
                waiting.set(here);
                crab.set_visible(here);
            }
        });
    });
    crab
}

fn snap(crab: &gtk::DrawingArea) {
    let (crab, frame) = (crab.downgrade(), Cell::new(0));
    glib::timeout_add_local(FRAME, move || {
        let Some(crab) = crab.upgrade() else { return glib::ControlFlow::Break };
        frame.set(frame.get() + 1);
        // Gone in the middle of a snap: he comes back with open claws.
        let over = frame.get() >= SNAPS * 2 || !crab.is_mapped();
        if !over && frame.get() % 2 == 1 {
            crab.add_css_class("shut");
        } else {
            crab.remove_css_class("shut");
        }
        crab.queue_draw();
        if over { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}
