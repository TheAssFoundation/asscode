//! A round gauge: the outline of a circle, drawn in the colour the working spinner has (the text colour), filled as far
//! as there is something left.
use gtk::{cairo, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    f64::consts::{FRAC_PI_2, TAU},
    rc::Rc,
    time::{Duration, Instant},
};

/// At or below this share left the ring is orange.
const LOW: f64 = 15.;

/// `left` is 0 to 100; None (no figure) draws the empty outline.
pub fn ring(size: i32, left: Option<f64>, says: &str) -> gtk::DrawingArea {
    let ring = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Img)
        .build();
    ring.add_css_class("ring");
    ring.update_property(&[gtk::accessible::Property::Label(says)]);
    ring.set_draw_func(move |ring, pen, width, height| {
        let line = (f64::from(size) / 9.).max(2.);
        let (x, y) = (f64::from(width) / 2., f64::from(height) / 2.);
        let radius = f64::from(width.min(height)) / 2. - line / 2.;
        let colour = ring.color();
        let (r, g, b) = (f64::from(colour.red()), f64::from(colour.green()), f64::from(colour.blue()));
        pen.set_line_width(line);
        pen.set_source_rgba(r, g, b, 0.2);
        pen.arc(x, y, radius, 0., TAU);
        let _ = pen.stroke();
        let Some(left) = left.map(|left| left.clamp(0., 100.)).filter(|left| *left > 0.) else { return };
        if left <= LOW {
            pen.set_source_rgba(0.85, 0.38, 0.23, 1.);
        } else {
            pen.set_source_rgba(r, g, b, f64::from(colour.alpha()));
        }
        pen.set_line_cap(cairo::LineCap::Round);
        pen.arc(x, y, radius, -FRAC_PI_2, -FRAC_PI_2 + TAU * left / 100.);
        let _ = pen.stroke();
    });
    ring
}

thread_local!(static LAST_TIP: Cell<Option<Instant>> = const { Cell::new(None) });

/// A tooltip that opens above its ring. GTK puts its own tooltips below and leaves it to the desktop to turn them over,
/// which cuts them off at the bottom edge of the screen. This one is a popover that the theme draws as a tooltip, with
/// GTK's own waiting times: half a second, and next to none when going on from one ring to the next.
pub fn tip_above(ring: &gtk::DrawingArea, says: &str) {
    let text = gtk::Label::builder().label(says).wrap(true).max_width_chars(50).build();
    let tip = glib::Object::builder::<gtk::Popover>()
        .property("css-name", "tooltip")
        .property("position", gtk::PositionType::Top)
        .property("has-arrow", false)
        .property("autohide", false)
        .property("can-focus", false)
        .property("can-target", false)
        .property("child", &text)
        .build();
    tip.set_offset(0, -4);
    tip.set_parent(ring);

    let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let hide = {
        let (tip, waiting) = (tip.downgrade(), Rc::clone(&waiting));
        move || {
            if let Some(timer) = waiting.take() {
                timer.remove();
            }
            if let Some(tip) = tip.upgrade().filter(|tip| tip.is_visible()) {
                tip.popdown();
                LAST_TIP.set(Some(Instant::now()));
            }
        }
    };
    let pointer = gtk::EventControllerMotion::new();
    let (shown, again) = (tip.downgrade(), hide.clone());
    pointer.connect_enter(move |_, _, _| {
        again();
        let going_on = LAST_TIP.get().is_some_and(|last| last.elapsed() < Duration::from_millis(500));
        let (tip, done) = (shown.clone(), Rc::clone(&waiting));
        let timer = glib::timeout_add_local_once(Duration::from_millis(if going_on { 60 } else { 500 }), move || {
            done.take();
            if let Some(tip) = tip.upgrade() {
                tip.popup();
            }
        });
        waiting.replace(Some(timer));
    });
    let left = hide.clone();
    pointer.connect_leave(move |_| left());
    ring.add_controller(pointer);
    let press = gtk::EventControllerLegacy::new();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pressed = hide.clone();
    press.connect_event(move |_, event| {
        if event.event_type() == gtk::gdk::EventType::ButtonPress {
            pressed();
        }
        glib::Propagation::Proceed
    });
    ring.add_controller(press);
    ring.connect_unmap(move |_| hide());
    ring.connect_destroy(move |_| tip.unparent());
}
