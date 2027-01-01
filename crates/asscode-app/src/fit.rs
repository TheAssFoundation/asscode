//! AssCode takes the size it is given. The owner's desktop tiles every window and never asks how large a program would
//! like to be, so nothing here may depend on a fixed size: rows wrap, pages scroll when they are longer than the window,
//! and the panes stand side by side or above each other.
use gtk::{glib, prelude::*, subclass::prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// A row's widget that takes the spare room is given at least this much (or its own minimum) before the row breaks.
const GROWS_FROM: i32 = 180;

/// Like CSS `flex-wrap`: children stand in a row at their natural width and go on to the next line when it is full.
/// Those that expand share what is left of their line.
#[derive(Default)]
pub struct WrapImp {
    gap: Cell<i32>,
}

#[glib::object_subclass]
impl ObjectSubclass for WrapImp {
    const NAME: &'static str = "AssCodeWrap";
    type Type = Wrap;
    type ParentType = gtk::LayoutManager;
}

impl ObjectImpl for WrapImp {}

struct Item {
    widget: gtk::Widget,
    width: i32,
    grows: bool,
}

/// Which items stand on which line, for items of these widths.
fn lines(widths: &[i32], gap: i32, room: i32) -> Vec<std::ops::Range<usize>> {
    let mut lines = Vec::new();
    let (mut start, mut used) = (0, 0);
    for (at, width) in widths.iter().enumerate() {
        if at > start && used + gap + width > room {
            lines.push(start..at);
            (start, used) = (at, *width);
        } else {
            used += width + if at > start { gap } else { 0 };
        }
    }
    if start < widths.len() {
        lines.push(start..widths.len());
    }
    lines
}

impl WrapImp {
    fn items(&self, row: &gtk::Widget) -> Vec<Item> {
        let mut items = Vec::new();
        let mut child = row.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.should_layout() {
                let (least, natural, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
                let grows = widget.compute_expand(gtk::Orientation::Horizontal);
                let width = if grows { natural.min(GROWS_FROM).max(least) } else { natural };
                items.push(Item { widget, width, grows });
            }
        }
        items
    }

    /// The items line by line, each with the width it gets in a row of `room`.
    fn arrange(&self, row: &gtk::Widget, room: i32) -> Vec<Vec<Item>> {
        let gap = self.gap.get();
        let mut items = self.items(row);
        items.iter_mut().for_each(|item| item.width = item.width.min(room));
        let widths: Vec<i32> = items.iter().map(|item| item.width).collect();
        let mut items = items.into_iter();
        lines(&widths, gap, room)
            .into_iter()
            .map(|range| {
                let mut line: Vec<Item> = items.by_ref().take(range.len()).collect();
                let used = line.iter().map(|item| item.width).sum::<i32>() + gap * (line.len() as i32 - 1);
                let mut left = (room - used).max(0);
                let mut growing = line.iter().filter(|item| item.grows).count() as i32;
                for item in line.iter_mut().filter(|item| item.grows) {
                    let share = left / growing;
                    item.width += share;
                    left -= share;
                    growing -= 1;
                }
                line
            })
            .collect()
    }
}

impl LayoutManagerImpl for WrapImp {
    fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
        gtk::SizeRequestMode::HeightForWidth
    }

    fn measure(&self, row: &gtk::Widget, orientation: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
        let gap = self.gap.get();
        if orientation == gtk::Orientation::Horizontal {
            let (mut least, mut natural, mut count) = (0, 0, 0);
            let mut child = row.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if widget.should_layout() {
                    let (min, wants, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
                    least = least.max(min);
                    natural += wants;
                    count += 1;
                }
            }
            return (least, (natural + gap * (count - 1).max(0)).max(least), -1, -1);
        }
        let room = if size < 0 { i32::MAX / 4 } else { size };
        let arranged = if size < 0 { vec![self.items(row)] } else { self.arrange(row, room) };
        let (mut least, mut natural) =
            (gap * (arranged.len() as i32 - 1).max(0), gap * (arranged.len() as i32 - 1).max(0));
        for line in &arranged {
            let heights = line.iter().map(|item| item.widget.measure(gtk::Orientation::Vertical, item.width));
            let (min, wants) = heights.fold((0, 0), |(a, b), (min, wants, _, _)| (a.max(min), b.max(wants)));
            least += min;
            natural += wants;
        }
        (least, natural, -1, -1)
    }

    fn allocate(&self, row: &gtk::Widget, width: i32, height: i32, _: i32) {
        let gap = self.gap.get();
        let arranged = self.arrange(row, width);
        // Each line as high as it likes, or as low as it can be when the row did not get that much.
        let tall = |natural: bool| -> Vec<i32> {
            let height = |item: &Item| {
                let (least, wants, _, _) = item.widget.measure(gtk::Orientation::Vertical, item.width);
                if natural { wants } else { least }
            };
            arranged.iter().map(|line| line.iter().map(height).max().unwrap_or(0)).collect()
        };
        let mut heights = tall(true);
        if heights.iter().sum::<i32>() + gap * (heights.len() as i32 - 1) > height {
            heights = tall(false);
        }
        if let [only] = heights.as_mut_slice() {
            *only = height.max(*only);
        }
        let mut y = 0;
        for (line, tall) in arranged.iter().zip(heights) {
            let mut x = 0;
            for item in line {
                let place = gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x as f32, y as f32));
                item.widget.allocate(item.width, tall, -1, Some(place));
                x += item.width + gap;
            }
            y += tall + gap;
        }
    }
}

glib::wrapper! {
    pub struct Wrap(ObjectSubclass<WrapImp>) @extends gtk::LayoutManager;
}

/// A row that breaks onto more lines when it is narrower than its widgets.
pub fn row(gap: i32) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let layout: Wrap = glib::Object::new();
    layout.imp().gap.set(gap);
    row.set_layout_manager(Some(layout));
    row
}

/// A page of the window: as large as the room there is, and scrolled when its content is longer. Without this the longest
/// page set the whole window's smallest height, and a shorter tile cut off the bottom.
pub fn page(content: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(content)
        .hexpand(true)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

/// Calls `changed` with the window's width and height whenever they change, after the layout that is going on.
pub fn follow(window: &gtk::ApplicationWindow, changed: impl Fn(i32, i32) + 'static) {
    let changed = Rc::new(changed);
    let seen = Rc::new(Cell::new((0, 0)));
    window.connect_realize(move |window| {
        let Some(surface) = window.surface() else { return };
        let (changed, seen) = (Rc::clone(&changed), Rc::clone(&seen));
        surface.connect_layout(move |_, width, height| {
            if seen.replace((width, height)) != (width, height) {
                let changed = Rc::clone(&changed);
                glib::idle_add_local_once(move || changed(width, height));
            }
        });
    });
}

/// A list and its details: side by side, or the list above the details in a narrow window. The divider keeps its share
/// of the room, not a number of pixels; dragging it changes the share.
#[derive(Clone)]
pub struct Split {
    pub paned: gtk::Paned,
    /// The list's share side by side and above each other.
    shares: Rc<RefCell<(f64, f64)>>,
}

impl Split {
    pub fn new(list: &impl IsA<gtk::Widget>, details: &impl IsA<gtk::Widget>) -> Self {
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_vexpand(true);
        paned.set_start_child(Some(list));
        paned.set_end_child(Some(details));
        paned.set_resize_start_child(false);
        paned.set_resize_end_child(true);
        // Neither side is ever drawn smaller than it can be (that cuts it off).
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        let this = Self { paned, shares: Rc::new(RefCell::new((0.28, 0.32))) };
        let split = this.clone();
        this.paned.connect_max_position_notify(move |_| split.place_soon());
        let dragged = gtk::EventControllerLegacy::new();
        dragged.set_propagation_phase(gtk::PropagationPhase::Capture);
        let split = this.clone();
        let before = Cell::new(0);
        dragged.connect_event(move |_, event| {
            match event.event_type() {
                gtk::gdk::EventType::ButtonPress => before.set(split.paned.position()),
                gtk::gdk::EventType::ButtonRelease if split.paned.position() != before.get() => split.remember(),
                _ => {}
            }
            glib::Propagation::Proceed
        });
        this.paned.add_controller(dragged);
        this
    }

    fn extent(&self) -> f64 {
        f64::from(if self.paned.orientation() == gtk::Orientation::Horizontal {
            self.paned.width()
        } else {
            self.paned.height()
        })
    }

    fn remember(&self) {
        let share = f64::from(self.paned.position()) / self.extent().max(1.);
        let mut shares = self.shares.borrow_mut();
        if self.paned.orientation() == gtk::Orientation::Horizontal {
            shares.0 = share;
        } else {
            shares.1 = share;
        }
    }

    fn place_soon(&self) {
        let paned = self.paned.downgrade();
        let shares = Rc::clone(&self.shares);
        glib::idle_add_local_once(move || {
            let Some(paned) = paned.upgrade() else { return };
            let across = paned.orientation() == gtk::Orientation::Horizontal;
            let (share, room) =
                if across { (shares.borrow().0, paned.width()) } else { (shares.borrow().1, paned.height()) };
            let wanted = ((share * f64::from(room)).round() as i32).clamp(paned.min_position(), paned.max_position());
            if room > 0 && paned.position() != wanted {
                paned.set_position(wanted);
            }
        });
    }

    pub fn narrow(&self, narrow: bool) {
        let wanted = if narrow { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
        if self.paned.orientation() != wanted {
            self.paned.set_orientation(wanted);
            self.place_soon();
        }
    }
}

#[test]
fn a_row_breaks_where_it_is_full() {
    assert_eq!(lines(&[50, 50, 50], 10, 170).len(), 1);
    assert_eq!(lines(&[50, 50, 50], 10, 169), [0..2, 2..3]);
    assert_eq!(lines(&[200, 50], 10, 100), [0..1, 1..2], "one that is too wide stands alone");
    assert_eq!(lines(&[], 10, 100), Vec::<std::ops::Range<usize>>::new());
}
