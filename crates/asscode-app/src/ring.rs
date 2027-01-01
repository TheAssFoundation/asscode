//! A round gauge: the outline of a circle, drawn in the colour the working spinner has (the text colour), filled as far
//! as there is something left.
use gtk::{cairo, prelude::*};
use std::f64::consts::{FRAC_PI_2, TAU};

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
