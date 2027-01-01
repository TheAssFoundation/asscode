//! The Chat page: open chats as tabs, an "Open chat…" list of every chat, a conversation view that streams the
//! model's answer, and a message box. Each message runs as its own turn process (`--chat-turn`), so the window stays
//! responsive and Stop can end exactly that turn.
mod actions;
mod attachments;
pub mod composer;
mod conversation;
mod markdown;
mod reading;
mod reviewer;
mod sending;
mod setup;
pub(crate) use setup::is_claude;
mod tabs;
mod tool_tree;
use crate::widgets::{date, label};
use asscode_core::chat;
use asscode_providers::{Provider, Status};
use chat::attachment::Attachment;
use gtk::{gio, glib, pango, prelude::*};
use reading::Block;

/// A button that shows only its icon; the tooltip says what it does and is its accessible name too.
fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tip));
    button.update_property(&[gtk::accessible::Property::Label(tip)]);
    button
}
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    rc::Rc,
    time::{Duration, Instant},
};

/// An open tab: a chat on disk, or a new chat whose provider is still being chosen.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Tab {
    Draft,
    Chat(String),
}

#[derive(Default)]
struct State {
    tabs: Vec<Tab>,
    files: HashMap<Tab, Vec<Attachment>>,
    sent_files: HashMap<String, (String, Vec<Attachment>)>,
    active: Option<Tab>,
    editing: Option<Tab>,
    files_changed: bool,
    epoch: u64,
    /// Turn workers started by this window, by chat id.
    workers: HashMap<String, Child>,
    /// What the conversation view shows now (re-rendered only when it changes).
    shown: Option<String>,
    showing_changes: bool,
    /// The blocks the view shows now.
    shown_blocks: Vec<Block>,
    /// The whole conversation; the view shows it from block `first` on.
    talk: Vec<Block>,
    first: usize,
    /// The owner asked for earlier messages.
    earlier: bool,
    /// Count the chat's videos again (after a turn ended or another chat was opened).
    recount_videos: bool,
}

impl Tab {
    fn id(&self) -> Option<&str> {
        match self {
            Self::Chat(id) => Some(id),
            Self::Draft => None,
        }
    }
}

impl State {
    fn flush(&mut self, store: &Path, buffer: &gtk::TextBuffer) -> anyhow::Result<()> {
        if let Some(tab) = &self.editing
            && (buffer.is_modified() || self.files_changed)
        {
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            let files = self.files.get(tab).map(Vec::as_slice).unwrap_or_default();
            chat::attachment::save_draft(store, tab.id(), &text, files)?;
            buffer.set_modified(false);
            self.files_changed = false;
        }
        Ok(())
    }

    fn switch_input(&mut self, store: &Path, buffer: &gtk::TextBuffer) -> anyhow::Result<()> {
        if self.editing == self.active {
            return Ok(());
        }
        self.flush(store, buffer)?;
        self.epoch += 1;
        if let Some(old) = self.editing.take() {
            self.files.remove(&old);
        }
        buffer.set_text("");
        buffer.set_modified(false);
        if let Some(tab) = self.active.clone() {
            let (text, files) = chat::attachment::load_draft(store, tab.id())?;
            if !files.is_empty() {
                self.files.insert(tab.clone(), files);
            }
            buffer.set_text(&text);
            buffer.set_modified(false);
            self.editing = Some(tab);
        }
        Ok(())
    }

    fn files(&self) -> &[Attachment] {
        self.active.as_ref().and_then(|tab| self.files.get(tab)).map(Vec::as_slice).unwrap_or_default()
    }
}

pub struct ChatPage {
    pub follow: gtk::CheckButton,
    pub root: gtk::Box,
    /// Open a chat (by id) in a tab and show it.
    pub open: Rc<dyn Fn(String)>,
    /// Call when the provider list changes.
    pub refresh_providers: Rc<dyn Fn()>,
    /// The message box's height, which the owner can change.
    pub composer: composer::Composer,
}

fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude",
        Provider::OpenAi => "OpenAI",
        Provider::Ollama => "Ollama",
    }
}

/// What every part of the page needs.
#[derive(Clone)]
struct Page {
    state: Rc<RefCell<State>>,
    store: PathBuf,
    /// The line at the bottom of the window.
    notice: gtk::Label,
}

impl Page {
    /// The id of the chat in the open tab.
    fn active_chat(&self) -> impl Fn() -> Option<String> + Clone + use<> {
        let state = Rc::clone(&self.state);
        move || match state.borrow().active.clone() {
            Some(Tab::Chat(id)) => Some(id),
            _ => None,
        }
    }
}

pub fn build(
    store: PathBuf,
    parent: gtk::ApplicationWindow,
    providers: Rc<RefCell<Vec<Status>>>,
    away: Rc<RefCell<Vec<Status>>>,
    gate: crate::sign_in::Gate,
    policy: Rc<dyn Fn() -> Option<PathBuf>>,
    notice: gtk::Label,
) -> ChatPage {
    let page = Page { state: Rc::default(), store, notice };
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    inner.set_margin_top(10);
    inner.set_margin_bottom(10);
    inner.set_margin_start(10);
    inner.set_margin_end(10);
    inner.set_vexpand(true);
    root.append(&inner);

    let tabs = tabs::Tabs::new(&inner);
    let setup = setup::Setup::new(&inner, providers, away, policy);
    let tools = tool_tree::ToolTree::new();
    inner.append(&tools.root);

    let conversation = conversation::Conversation::new(&page, &inner);

    let input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(8)
        .right_margin(8)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    input.set_widget_name("chat-input");
    let input_scroll = gtk::ScrolledWindow::builder().child(&input).build();
    let composer = composer::Composer::new(&inner, &input_scroll, &input);
    inner.append(&composer.handle);
    let tray = attachments::Tray::new(&page.state, &page.notice, &parent, &inner, composer.widget(), &input);
    let actions = actions::Actions::new(&inner);
    let setup::Lists { show_models, refresh_providers } = setup.connect();

    // Flush even when the window closes immediately after a drop or keystroke.
    {
        let (Page { state, store, notice }, buffer) = (page.clone(), input.buffer());
        parent.connect_close_request(move |_| {
            if let Err(e) = state.borrow_mut().flush(&store, &buffer) {
                notice.set_text(&format!("Could not save draft: {e}"));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    let rebuild_tabs = tabs.connect(&page, &root, &setup, &show_models, &tray, &input);
    sending::connect(&page, &setup, gate, &input, &tray, &rebuild_tabs, &actions);
    actions.connect(&page, &parent);
    let open = tabs::opener(&page, &rebuild_tabs);
    actions.connect_review(&page, &parent, &root, &open);
    let follow = conversation.follow.clone();

    // Keep the view current: stream the running answer, pick up finished ones, reap finished workers.
    {
        let root_weak = root.downgrade();
        let (inner, composer) = (inner.downgrade(), composer.clone());
        let mut workers = sending::Workers::new();
        let mut shown = conversation::Shown::default();
        let mut named: Option<(String, String)> = None;
        glib::timeout_add_local(Duration::from_millis(350), move || {
            let Some(root) = root_weak.upgrade() else { return glib::ControlFlow::Break };
            let ended = workers.look_after(&page, &input, &rebuild_tabs);
            if !root.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            let active = page.state.borrow().active.clone();
            let chat = match &active {
                Some(Tab::Chat(id)) => chat::load(&page.store, id).ok(),
                _ => None,
            };
            // The chat got a new title while it was open.
            let title = chat.as_ref().map(|chat| (chat.id.clone(), chat.title.clone()));
            if let (Some(now), Some(before)) = (&title, &named)
                && now.0 == before.0
                && now.1 != before.1
            {
                rebuild_tabs();
            }
            named = title;
            if let Some(inner) = inner.upgrade() {
                tools.fit(inner.height());
                composer.fit();
            }
            let busy = chat.as_ref().is_some_and(|chat| chat::running(&page.store, &chat.id).is_some());
            conversation.answering.set(busy);
            actions.show(&page, active.is_some(), chat.as_ref(), busy);
            conversation.show(&mut shown, &page, &tools, chat.as_ref(), busy, &ended);
            glib::ControlFlow::Continue
        });
    }
    ChatPage { root, open, refresh_providers, follow, composer }
}
