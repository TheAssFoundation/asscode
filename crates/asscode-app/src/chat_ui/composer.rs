//! The message box's height: the owner drags the handle above it, and it grows with the text up to half the page.
use gtk::{glib, prelude::*, subclass::prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Height in pixels while the text is short and nobody dragged the handle.
pub const REST: i32 = 120;
const LEAST: i32 = 70;
/// What dragging always leaves for the conversation.
const TALK: i32 = 160;

/// `rest`: the owner's height. `cap`: set when they dragged the box smaller than its text; it holds until the box is
/// empty again.
fn height(rest: i32, text: i32, half: i32, cap: Option<i32>) -> i32 {
    rest.max(text.min(cap.unwrap_or(half))).max(LEAST)
}

/// The height to ask for, from the text's own.
type Natural = Box<dyn Fn(i32) -> i32>;

/// One child that may be as small as it likes but asks for the height `natural` makes of its text.
#[derive(Default)]
pub struct GrowImp {
    natural: RefCell<Option<Natural>>,
}

#[glib::object_subclass]
impl ObjectSubclass for GrowImp {
    const NAME: &'static str = "AssCodeGrow";
    type Type = Grow;
    type ParentType = gtk::LayoutManager;
}

impl ObjectImpl for GrowImp {}

impl LayoutManagerImpl for GrowImp {
    fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
        gtk::SizeRequestMode::HeightForWidth
    }

    fn measure(&self, holder: &gtk::Widget, orientation: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
        let Some(child) = holder.first_child() else { return (0, 0, -1, -1) };
        let (least, mut wanted, _, _) = child.measure(orientation, size);
        if orientation == gtk::Orientation::Vertical
            && let Some(natural) = self.natural.borrow().as_ref()
        {
            wanted = natural(wanted).max(least);
        }
        (least, wanted, -1, -1)
    }

    fn allocate(&self, holder: &gtk::Widget, width: i32, height: i32, baseline: i32) {
        if let Some(child) = holder.first_child() {
            child.allocate(width, height, baseline, None);
        }
    }
}

glib::wrapper! {
    pub struct Grow(ObjectSubclass<GrowImp>) @extends gtk::LayoutManager;
}

type Changed = Rc<RefCell<Option<Box<dyn Fn(i32)>>>>;

#[derive(Clone)]
pub struct Composer {
    pub(super) handle: gtk::Box,
    holder: gtk::Box,
    page: gtk::Box,
    text: gtk::ScrolledWindow,
    rest: Rc<Cell<i32>>,
    cap: Rc<Cell<Option<i32>>>,
    seen: Rc<Cell<i32>>,
    changed: Changed,
}

impl Composer {
    /// Puts `text` (the scrolled message box, already in the page) under a handle at the end of `page`'s composer.
    pub(super) fn new(page: &gtk::Box, text: &gtk::ScrolledWindow, input: &gtk::TextView) -> Self {
        text.set_propagate_natural_height(true);
        text.set_min_content_height(LEAST);
        text.add_css_class("chat-box");
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let handle = gtk::Box::new(gtk::Orientation::Vertical, 0);
        handle.set_vexpand(false);
        handle.set_widget_name("chat-resize");
        handle.add_css_class("chat-resize");
        handle.set_cursor_from_name(Some("row-resize"));
        handle.set_tooltip_text(Some("Drag to resize the message box. Double-click for the normal size."));
        let grip = gtk::Box::new(gtk::Orientation::Vertical, 0);
        grip.add_css_class("grip");
        grip.set_halign(gtk::Align::Center);
        grip.set_valign(gtk::Align::Center);
        grip.set_vexpand(true);
        handle.append(&grip);
        style();
        let this = Self {
            handle,
            holder,
            page: page.clone(),
            text: text.clone(),
            rest: Rc::new(Cell::new(REST)),
            cap: Rc::default(),
            seen: Rc::default(),
            changed: Rc::default(),
        };
        this.arrange();
        this.listen();
        let cap = Rc::clone(&this.cap);
        input.buffer().connect_changed(move |buffer| {
            if buffer.char_count() == 0 {
                cap.set(None);
            }
        });
        this
    }

    /// The widget to place where the scrolled message box goes.
    pub(super) fn widget(&self) -> &gtk::Box {
        &self.holder
    }

    fn arrange(&self) {
        let (page, rest, cap) = (self.page.downgrade(), Rc::clone(&self.rest), Rc::clone(&self.cap));
        let layout: Grow = glib::Object::new();
        *layout.imp().natural.borrow_mut() = Some(Box::new(move |text| {
            let page = page.upgrade().map_or(0, |page| page.height());
            // Before the page has a size, half of it is unknown.
            let half = if page > 0 { page / 2 } else { REST };
            height(rest.get(), text, half, cap.get())
        }));
        self.holder.set_layout_manager(Some(layout));
        self.holder.append(&self.text);
    }

    fn listen(&self) {
        let drag = gtk::GestureDrag::new();
        // Pointer height on the page and the box's height when the drag began. The handle moves along, so its own
        // coordinates cannot be compared.
        let from = Rc::new(Cell::new((0.0, 0)));
        let on_page = |this: &Self, x: f64, y: f64| {
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            this.handle.compute_point(&this.page, &point).map(|point| f64::from(point.y()))
        };
        let (this, start) = (self.clone(), Rc::clone(&from));
        drag.connect_drag_begin(move |_, x, y| {
            start.set((on_page(&this, x, y).unwrap_or_default(), this.holder.height()));
        });
        let (this, start) = (self.clone(), Rc::clone(&from));
        drag.connect_drag_update(move |drag, dx, dy| {
            let Some((x, y)) = drag.start_point() else { return };
            let Some(now) = on_page(&this, x + dx, y + dy) else { return };
            let (then, height) = start.get();
            this.resize(height + (then - now).round() as i32);
        });
        // The handle followed the pointer, so the drag's own distance ends near zero: compare heights.
        let this = self.clone();
        drag.connect_drag_end(move |_, _, _| {
            if this.holder.height() != from.get().1 {
                this.save();
            }
        });
        self.handle.add_controller(drag);
        let click = gtk::GestureClick::new();
        let this = self.clone();
        click.connect_pressed(move |_, presses, _, _| {
            if presses == 2 {
                this.cap.set(None);
                this.set(REST);
                this.save();
            }
        });
        self.handle.add_controller(click);
    }

    /// The owner wants the box this high.
    pub(super) fn resize(&self, wanted: i32) {
        let most = (self.page.height() - TALK).max(LEAST);
        let wanted = wanted.clamp(LEAST, most);
        let (_, text, _, _) = self.text.measure(gtk::Orientation::Vertical, self.holder.width().max(-1));
        self.cap.set((wanted < text).then_some(wanted));
        self.set(wanted);
    }

    pub fn set(&self, rest: i32) {
        self.rest.set(rest.max(LEAST));
        self.holder.queue_resize();
    }

    fn save(&self) {
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed(self.rest.get());
        }
    }

    pub fn connect_changed(&self, changed: impl Fn(i32) + 'static) {
        *self.changed.borrow_mut() = Some(Box::new(changed));
    }

    /// Half the page moved because the window was resized.
    pub(super) fn fit(&self) {
        let page = self.page.height();
        if self.seen.replace(page) != page {
            let holder = self.holder.clone();
            glib::idle_add_local_once(move || holder.queue_resize());
        }
    }
}

fn style() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        ".chat-box, .chat-tools-tree { border: 1px solid alpha(currentColor, .22); border-radius: 8px; }
         .chat-box:focus-within { border-color: alpha(currentColor, .5); }
         .chat-tools-tree { padding: 6px 10px; }
         .chat-tool, .chat-tool-group { padding: 3px 0; }
         .chat-resize { min-height: 12px; }
         .chat-resize .grip { min-width: 72px; min-height: 4px; border-radius: 2px; background: alpha(currentColor, .3); }
         .chat-resize:hover .grip { background: alpha(currentColor, .7); }",
    );
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

#[test]
fn the_box_grows_with_its_text_to_half_the_page_and_obeys_the_handle() {
    assert_eq!(height(120, 40, 400, None), 120, "short text: the owner's height");
    assert_eq!(height(120, 260, 400, None), 260, "grows");
    assert_eq!(height(120, 5000, 400, None), 400, "stops at half, then scrolls");
    assert_eq!(height(600, 5000, 400, None), 600, "dragged past half");
    assert_eq!(height(90, 5000, 400, Some(90)), 90, "dragged smaller than its text");
    assert_eq!(height(10, 10, 400, None), LEAST);
}
