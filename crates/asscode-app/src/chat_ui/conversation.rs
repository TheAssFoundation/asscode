//! The conversation view: it draws the blocks, follows new text at its end, and stays where the owner scrolled to.
use super::{
    reading::{ROOM, Reading, is_owner, weight, window_start},
    *,
};

pub(super) struct Conversation {
    view: gtk::TextView,
    transcript: gtk::ScrolledWindow,
    pub(super) follow: gtk::CheckButton,
    /// The open chat is answering now.
    pub(super) answering: Rc<Cell<bool>>,
    scrolled: Scrolled,
    end: Rc<End>,
}

/// What the view showed at the last refresh.
#[derive(Default)]
pub(super) struct Shown {
    replying: Option<String>,
    reading: Reading,
    /// The saved copies the shown diffs were made from.
    diffed: Vec<Option<std::time::SystemTime>>,
    /// The chat whose finished answer was already scrolled to; its worker can end a little later.
    settled: Option<String>,
}

impl Conversation {
    pub(super) fn new(page: &Page, inner: &gtk::Box) -> Self {
        let state = &page.state;
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(8)
            .right_margin(8)
            .top_margin(6)
            .bottom_margin(6)
            .build();
        view.set_widget_name("chat-view");
        view.buffer().create_tag(Some("who"), &[("weight", &700i32)]);
        view.buffer().create_tag(Some("owner"), &[("paragraph-background-rgba", &owner_tint(&view))]);
        markdown::setup(&view.buffer());
        let follow = gtk::CheckButton::with_label("Follow new output while the agent replies");
        follow.set_widget_name("chat-follow");
        let transcript =
            gtk::ScrolledWindow::builder().child(&view).min_content_height(110).vexpand(true).hexpand(true).build();
        markdown::fit_code_boxes(&view, &transcript);
        // Over the conversation: back to its end, and at its start the messages that are not laid out.
        let over = gtk::Overlay::builder().child(&transcript).build();
        let skip = gtk::Button::with_label("Skip to end ↓");
        skip.set_widget_name("chat-skip");
        skip.set_tooltip_text(Some("Go to the newest message and stay there"));
        skip.set_halign(gtk::Align::End);
        let earlier = gtk::Button::with_label("Show earlier messages");
        earlier.set_widget_name("chat-earlier");
        earlier.set_halign(gtk::Align::Center);
        earlier.set_valign(gtk::Align::Start);
        skip.set_valign(gtk::Align::End);
        for button in [&skip, &earlier] {
            button.add_css_class("chat-over");
            button.set_margin_top(10);
            button.set_margin_bottom(14);
            button.set_margin_end(22);
            button.set_focus_on_click(false);
            button.set_visible(false);
            over.add_overlay(button);
        }
        inner.append(&over);
        let scrolled = scrolls_by_hand(&transcript);
        let answering = Rc::new(Cell::new(false));
        let end = {
            let (answering, follow) = (Rc::clone(&answering), follow.clone());
            stay_at_the_end(&transcript, &scrolled, move || answering.get() && follow.is_active())
        };
        {
            let (to_end, asked) = (Rc::clone(&end), Rc::clone(state));
            skip.connect_clicked(move |_| to_end.skip());
            earlier.connect_clicked(move |_| asked.borrow_mut().earlier = true);
            let (state, skip, earlier) = (Rc::clone(state), skip.clone(), earlier.clone());
            end.watch(move |place, at_end| {
                skip.set_visible(!at_end && place.upper() - place.page_size() - place.value() > 24.);
                earlier.set_visible(state.borrow().first > 0 && place.value() < 60.);
            });
        }
        Self { view, transcript, follow, answering, scrolled, end }
    }

    /// Stream the running answer and pick up finished ones. `ended`: the chats whose turn has just ended.
    pub(super) fn show(
        &self,
        shown: &mut Shown,
        page: &Page,
        tools: &tool_tree::ToolTree,
        chat: Option<&chat::Chat>,
        busy: bool,
        ended: &[String],
    ) {
        let Self { view, transcript, follow, scrolled, end, .. } = self;
        let Shown { replying, reading, diffed, settled } = shown;
        let Page { state, store, .. } = page;
        let showing_changes = state.borrow().showing_changes;
        let adjustment = transcript.vadjustment();
        let position = adjustment.value();
        // What is shown: "chat:<id>" (the conversation, updated in place) or the file changes.
        let showing = match (chat, showing_changes) {
            (Some(chat), true) => format!("changes:{}", chat.id),
            (Some(chat), false) => format!("chat:{}", chat.id),
            (None, _) => String::new(),
        };
        let fresh = state.borrow().shown.as_ref() != Some(&showing);
        if fresh {
            *reading = Reading::default();
        }
        let news = match chat {
            Some(chat) => reading.read(store, chat),
            None => fresh.then(Vec::new),
        };
        let talked = news.is_some();
        if let Some(blocks) = news {
            let (talk, calls) = tool_tree::split(blocks);
            tools.show(chat.map_or("", |chat| &chat.id), &calls, busy);
            state.borrow_mut().talk = talk;
        }
        let wants_earlier = std::mem::take(&mut state.borrow_mut().earlier) && !showing_changes;
        // Only the newest part is laid out. It moves along when a long answer has been read at its end.
        let talk = std::mem::take(&mut state.borrow_mut().talk);
        let before = state.borrow().first.min(talk.len());
        let first = if fresh {
            window_start(&talk)
        } else if wants_earlier {
            window_start(&talk[..before])
        } else if talked && end.reached.get() && talk[before..].iter().map(weight).sum::<usize>() > ROOM * 5 / 2 {
            window_start(&talk)
        } else {
            before
        };
        let moved = first != before && !fresh;
        state.borrow_mut().first = if showing_changes { 0 } else { first };
        let changed = match (chat, showing_changes) {
            (Some(chat), true) => {
                let copies: Vec<_> = chat::turns(store, &chat.id)
                    .iter()
                    .map(|(_, dir)| asscode_mcp::changes::stamp(&dir.join("undo")))
                    .collect();
                if fresh || copies != *diffed {
                    *diffed = copies;
                    let diffs = chat::diffs(store, &chat.id);
                    let diffs = if diffs.is_empty() { "No tracked changes left to undo." } else { &diffs };
                    let buffer = view.buffer();
                    buffer.set_text(diffs);
                    crate::ui::colour_diff(&buffer);
                    state.borrow_mut().shown_blocks.clear();
                    true
                } else {
                    false
                }
            }
            (Some(_), false) => {
                if fresh || moved {
                    show_blocks(view, &talk[first..], state);
                    true
                } else {
                    talked && update_blocks(view, &talk[first..], state)
                }
            }
            (None, _) => {
                if fresh {
                    view.buffer().set_text("");
                    state.borrow_mut().shown_blocks.clear();
                }
                fresh
            }
        };
        state.borrow_mut().talk = talk;
        state.borrow_mut().shown = Some(showing);
        let done = chat.is_some_and(|c| {
            let answered = !busy && replying.as_ref() == Some(&c.id);
            let ended = !busy && ended.contains(&c.id) && settled.take().as_ref() != Some(&c.id);
            if answered && !ended {
                *settled = Some(c.id.clone());
            }
            answered || ended
        });
        *replying = chat.filter(|_| busy).map(|c| c.id.clone());
        if !showing_changes && (changed || done) {
            // A chat opens at its newest message. While an answer is written, one who scrolled up is left there.
            if fresh {
                end.reached.set(true);
            }
            let must = done || fresh;
            let bottom = !wants_earlier && (must || moved || (busy && follow.is_active() && end.reached.get()));
            // Earlier messages come in above what is being read.
            let below = wants_earlier.then(|| adjustment.upper() - position);
            // GTK recalculates wrapped line heights during layout, after idle callbacks.
            let frames = Cell::new(0);
            let previous = Cell::new(-1.);
            let (hand, touched, follow) = (scrolled.clone(), scrolled.get(), follow.clone());
            view.add_tick_callback(move |_, _| {
                frames.set(frames.get() + 1);
                if frames.get() == 1 {
                    return glib::ControlFlow::Continue;
                }
                let limit = (adjustment.upper() - adjustment.page_size()).max(0.0);
                // The owner scrolled or switched following off meanwhile: that counts.
                if hand.get() != touched || (bottom && !must && !moved && !follow.is_active()) {
                    return glib::ControlFlow::Break;
                }
                if previous.replace(limit) != limit {
                    adjustment.set_value(match below {
                        Some(below) => adjustment.upper() - below,
                        None if bottom => limit,
                        None => position.min(limit),
                    });
                }
                if frames.get() < 8 {
                    return glib::ControlFlow::Continue;
                }
                glib::ControlFlow::Break
            });
        }
    }
}

/// The tint behind the owner's messages: the desktop's accent, see-through so the glass still shows.
fn owner_tint(view: &gtk::TextView) -> gtk::gdk::RGBA {
    // Deprecated without a replacement: a text tag takes a colour, not a style class.
    #[allow(deprecated)]
    let accent = ["accent_bg_color", "theme_selected_bg_color"]
        .into_iter()
        .find_map(|name| view.style_context().lookup_color(name))
        .unwrap_or(gtk::gdk::RGBA::new(0.21, 0.52, 0.89, 1.));
    accent.with_alpha(0.18)
}

/// Draw one block at the end of the view: names in bold, text as text, the owner's messages on a tint.
fn draw_block(view: &gtk::TextView, block: &Block, previous: Option<&Block>) {
    let first = previous.is_none();
    let buffer = view.buffer();
    let mut end = buffer.end_iter();
    match block {
        Block::Speaker(name, tip) => {
            if !first {
                buffer.insert(&mut end, "\n");
            }
            let anchor = buffer.create_child_anchor(&mut end);
            let icon = gtk::Button::with_label(name);
            icon.add_css_class("flat");
            icon.set_tooltip_text(Some(tip));
            view.add_child_at_anchor(&icon, &anchor);
            let mut end = buffer.end_iter();
            buffer.insert(&mut end, "\n");
        }
        Block::Name(name) => {
            if !first {
                buffer.insert(&mut end, "\n");
            }
            let start = end.offset();
            buffer.insert(&mut end, name);
            let from = buffer.iter_at_offset(start);
            buffer.apply_tag_by_name("who", &from, &end);
            buffer.insert(&mut end, "\n");
            if is_owner(name) {
                buffer.apply_tag_by_name("owner", &buffer.iter_at_offset(start), &end);
            }
        }
        Block::Text(text) => {
            // The model spoke, used tools and spoke again: its comments stay apart.
            if matches!(previous, Some(Block::Text(_))) {
                buffer.insert(&mut end, "\n");
            }
            let at = buffer.end_iter();
            if let Some(mark) = buffer.mark("answer-start") {
                buffer.move_mark(&mark, &at);
            } else {
                buffer.create_mark(Some("answer-start"), &at, true);
            }
            markdown::insert(view, text);
        }
        // Your own messages get the same Markdown rendering as answers, so fenced code shows as a code box.
        Block::Literal(text) => {
            let start = end.offset();
            markdown::insert(view, text.trim_end());
            // AssCode's own notices are literal too.
            if matches!(previous, Some(Block::Name(name)) if is_owner(name)) {
                buffer.apply_tag_by_name("owner", &buffer.iter_at_offset(start), &buffer.end_iter());
            }
        }
        Block::Tool { .. } => {}
    }
}

/// Draw the whole conversation from scratch (another chat, or a change that is not just new output).
fn show_blocks(view: &gtk::TextView, blocks: &[Block], state: &Rc<RefCell<State>>) {
    view.buffer().set_text("");
    for (index, block) in blocks.iter().enumerate() {
        draw_block(view, block, index.checked_sub(1).map(|previous| &blocks[previous]));
    }
    state.borrow_mut().shown_blocks = blocks.to_vec();
}

/// Bring the view up to `blocks` by changing only what changed: text that grew gets its new end, new blocks are
/// added. Anything else redraws everything. Returns whether the view changed.
fn update_blocks(view: &gtk::TextView, blocks: &[Block], state: &Rc<RefCell<State>>) -> bool {
    let old = state.borrow().shown_blocks.clone();
    if old == blocks {
        return false;
    }
    if blocks.len() < old.len() {
        show_blocks(view, blocks, state);
        return true;
    }
    let buffer = view.buffer();
    for (index, (was, now)) in old.iter().zip(blocks).enumerate() {
        if was == now {
            continue;
        }
        match (was, now) {
            // Reparse only the streaming tail because closing a fence can change earlier formatting.
            (Block::Text(_), Block::Text(text)) if index == old.len() - 1 => {
                let mark = buffer.mark("answer-start").expect("drawn model block");
                buffer.delete(&mut buffer.iter_at_mark(&mark), &mut buffer.end_iter());
                markdown::insert(view, text);
            }
            _ => {
                show_blocks(view, blocks, state);
                return true;
            }
        }
    }
    for (index, block) in blocks.iter().enumerate().skip(old.len()) {
        draw_block(view, block, index.checked_sub(1).map(|previous| &blocks[previous]));
    }
    state.borrow_mut().shown_blocks = blocks.to_vec();
    true
}

type Scrolled = Rc<Cell<u64>>;

/// Counts the owner's own scrolling (wheel, touchpad, scrollbar), so that nothing moves the view under their hand.
fn scrolls_by_hand(transcript: &gtk::ScrolledWindow) -> Scrolled {
    let count = Rc::new(Cell::new(0));
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    let hand = Rc::clone(&count);
    wheel.connect_scroll(move |_, _, _| {
        hand.set(hand.get() + 1);
        glib::Propagation::Proceed
    });
    transcript.add_controller(wheel);
    if let Ok(bar) = transcript.vscrollbar().downcast::<gtk::Scrollbar>()
        && let Some(range) = bar.first_child().and_downcast::<gtk::Range>()
    {
        let hand = Rc::clone(&count);
        range.connect_change_value(move |_, _, _| {
            hand.set(hand.get() + 1);
            glib::Propagation::Proceed
        });
    }
    count
}

type Watch = Box<dyn Fn(&gtk::Adjustment, bool)>;

/// Whether the conversation is being read at its end, and the way back there.
struct End {
    transcript: glib::WeakRef<gtk::ScrolledWindow>,
    reached: Cell<bool>,
    room: Cell<f64>,
    seen: Cell<u64>,
    scrolled: Scrolled,
    watch: RefCell<Option<Watch>>,
    telling: Cell<bool>,
}

impl End {
    fn is_here(place: &gtk::Adjustment) -> bool {
        place.value() + place.page_size() >= place.upper() - 2.
    }

    /// After the layout that is going on now, unless the owner scrolls first.
    fn go(&self) {
        let (transcript, hand, touched) = (self.transcript.clone(), self.scrolled.clone(), self.scrolled.get());
        glib::idle_add_local_once(move || {
            if let Some(place) = transcript.upgrade().map(|transcript| transcript.vadjustment())
                && hand.get() == touched
            {
                place.set_value(place.upper() - place.page_size());
            }
        });
    }

    /// The owner asked for the end: go there and stay while GTK still corrects the heights of lines it had not laid
    /// out, unless the owner scrolls again.
    fn skip(self: &Rc<Self>) {
        let Some(transcript) = self.transcript.upgrade() else { return };
        // Whatever was still holding another place gives way.
        self.scrolled.set(self.scrolled.get() + 1);
        self.seen.set(self.scrolled.get());
        let (end, touched, calm) = (Rc::clone(self), self.scrolled.get(), Cell::new(0));
        transcript.add_tick_callback(move |transcript, _| {
            if end.scrolled.get() != touched {
                return glib::ControlFlow::Break;
            }
            let place = transcript.vadjustment();
            end.reached.set(true);
            calm.set(if Self::is_here(&place) { calm.get() + 1 } else { 0 });
            place.set_value(place.upper() - place.page_size());
            if calm.get() < 8 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
        transcript.queue_draw();
    }

    /// Call `watch` after the place, or what there is to scroll, has changed.
    fn watch(&self, watch: impl Fn(&gtk::Adjustment, bool) + 'static) {
        self.watch.replace(Some(Box::new(watch)));
    }

    /// Never during a layout, where nothing may be shown or hidden.
    fn tell(self: &Rc<Self>) {
        if self.telling.replace(true) {
            return;
        }
        let end = Rc::clone(self);
        glib::idle_add_local_once(move || {
            end.telling.set(false);
            if let (Some(transcript), Some(watch)) = (end.transcript.upgrade(), end.watch.borrow().as_ref()) {
                watch(&transcript.vadjustment(), end.reached.get());
            }
        });
    }
}

/// A conversation read at its end stays there when the message box or the tool tree takes room from it and, while an
/// answer is followed, also when text arrives or GTK corrects its line heights later. Scrolling away ends it.
fn stay_at_the_end(
    transcript: &gtk::ScrolledWindow,
    scrolled: &Scrolled,
    followed: impl Fn() -> bool + 'static,
) -> Rc<End> {
    let place = transcript.vadjustment();
    let end = Rc::new(End {
        transcript: transcript.downgrade(),
        reached: Cell::new(true),
        room: Cell::new(0.),
        seen: Cell::new(0),
        scrolled: scrolled.clone(),
        watch: RefCell::default(),
        telling: Cell::default(),
    });
    let followed = Rc::new(followed);
    let (state, follows) = (Rc::clone(&end), Rc::clone(&followed));
    place.connect_value_changed(move |place| {
        let by_hand = state.seen.replace(state.scrolled.get()) != state.scrolled.get();
        // GTK moves the view itself while it lays out new text: that is not leaving the end.
        if End::is_here(place) || by_hand || !follows() {
            state.reached.set(End::is_here(place));
        }
        state.tell();
    });
    let state = Rc::clone(&end);
    place.connect_changed(move |place| {
        // GTK reports a change of size with every layout, also when it is the same.
        let resized = state.room.replace(place.page_size()) != place.page_size();
        if End::is_here(place) {
            state.reached.set(true);
        } else if state.reached.get() && (resized || followed()) {
            state.go();
        } else {
            state.reached.set(false);
        }
        state.tell();
    });
    end
}
