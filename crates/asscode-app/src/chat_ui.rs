//! The Chat page: open chats as tabs, an "Open chat…" list of every chat, a conversation view that streams the
//! model's answer, and a message box. Each message runs as its own turn process (`--chat-turn`), so the window stays
//! responsive and Stop can end exactly that turn.
mod attachments;
pub mod composer;
mod markdown;
mod reviewer;
mod tool_tree;
use asscode_core::chat;
use asscode_providers::{Provider, Status};
use chat::attachment::Attachment;
use gtk::{gio, glib, pango, prelude::*};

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

/// One piece of the conversation view.
#[derive(Clone, Debug, PartialEq)]
enum Block {
    /// A speaker ("You", "Claude", "Claude (answering)").
    Name(String),
    Speaker(String, String),
    Text(String),
    Literal(String),
    /// A tool call. The page shows these in the tool tree (`tool_tree::split`), never in the conversation.
    Tool {
        key: String,
        title: String,
        detail: String,
    },
}

/// The short line a tool call is shown with: the tool and what it worked on.
fn tool_title(name: &str, args: &serde_json::Value) -> String {
    let field = |key: &str| args[key].as_str().map(|value| value.lines().next().unwrap_or_default().to_owned());
    let what = match name {
        "bash" => field("command")
            .map(|command| if args["background"] == true { format!("{command}  (background)") } else { command }),
        "search_files" => field("pattern").map(|pattern| match field("glob") {
            Some(glob) => format!("{pattern}  in {glob}"),
            None => pattern,
        }),
        "find_files" => field("glob"),
        "web_search" | "recall" => field("query"),
        "web_fetch" => field("url"),
        "ask_owner" => field("question").or_else(|| {
            let several = args["questions"].as_array()?;
            Some(format!("{} decisions: {}", several.len(), several.first()?["question"].as_str()?))
        }),
        "remember" => field("note"),
        "tell_owner" => field("message"),
        "shared_context" => field("action")
            .map(|action| format!("{action}  {}", field("query").or_else(|| field("id")).unwrap_or_default())),
        "run_command" => field("name"),
        "bash_job" => field("id").map(|id| format!("{id} {}", field("action").unwrap_or_default())),
        _ => field("path"),
    }
    .unwrap_or_default();
    let what: String =
        if what.chars().count() > 90 { format!("{}…", what.chars().take(90).collect::<String>()) } else { what };
    let context = match (name, args["desktop"].as_bool(), args["ram_scope"].as_str()) {
        ("bash", Some(true), _) => " (desktop)",
        ("bash", _, Some("vm")) => " (KVM sandbox)",
        ("bash", _, Some("build" | "small")) => " (RAM sandbox)",
        _ => "",
    };
    format!("{name}{context}  {what}")
}

/// The instruction files a turn was given, as a row of the tool tree: on the first turn, and again when they changed.
fn loaded_files(store: &Path, chat_id: &str, turn: u32) -> Option<Block> {
    let report = |turn: u32| {
        let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
        let bytes = std::fs::read(dir.join(asscode_providers::CONTEXT_REPORT)).ok()?;
        serde_json::from_slice::<asscode_context::read::Report>(&bytes).ok()
    };
    let now = report(turn)?;
    let empty = now.loaded.is_empty() && now.skipped.is_empty();
    if empty || (turn > 1 && report(turn - 1).as_ref() == Some(&now)) {
        return None;
    }
    let mut title = format!("instructions  {} file(s) loaded", now.loaded.len());
    if !now.skipped.is_empty() {
        title.push_str(&format!(", {} not loaded", now.skipped.len()));
    }
    Some(Block::Tool { key: format!("{chat_id}:{turn}:context"), title, detail: now.describe() })
}

/// A turn as it happened: the model's text with its tool calls in place (from the turn's stream), each call matched
/// to its outcome in the turn's tool log.
fn turn_blocks(store: &Path, chat_id: &str, turn: u32, running: bool) -> Option<Vec<Block>> {
    let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
    let stream = std::fs::read_to_string(dir.join("stream.txt")).ok()?;
    let mut outcomes: Vec<Option<serde_json::Value>> = std::fs::read_to_string(dir.join("tools.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).ok())
        .collect();
    let mut blocks: Vec<Block> = loaded_files(store, chat_id, turn).into_iter().collect();
    let mut text = String::new();
    let mut index = 0;
    for line in stream.split('\n') {
        let marker = line.strip_prefix("[tool: ").and_then(|rest| rest.strip_suffix(']'));
        let Some(marker) = marker else {
            text.push_str(line);
            text.push('\n');
            continue;
        };
        if !text.trim().is_empty() {
            blocks.push(Block::Text(text.trim().to_owned()));
        }
        text.clear();
        let (name, args) = marker.split_once(' ').unwrap_or((marker, "{}"));
        let args: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
        // Parallel commands may finish in a different order. Match Bash by command and mode, jobs by id.
        let wanted: Option<String> = args["command"].as_str().map(|command| command.chars().take(500).collect());
        let outcome = outcomes
            .iter_mut()
            .find(|entry| {
                entry.as_ref().is_some_and(|entry| {
                    if entry["tool"] != name {
                        return false;
                    }
                    let recorded = &entry["args"];
                    match name {
                        "bash" => {
                            (args["desktop"] == true) == (recorded["desktop"] == true)
                                && args["ram_scope"] == recorded["ram_scope"]
                                && wanted.as_deref().is_some_and(|command| recorded["command"] == command)
                        }
                        "bash_job" => {
                            args["id"].as_str().unwrap_or_default() == recorded["id"].as_str().unwrap_or_default()
                                && args["action"] == recorded["action"]
                        }
                        _ => true,
                    }
                })
            })
            .and_then(Option::take);
        let (mark, result) = match &outcome {
            Some(entry) => {
                let verdict = asscode_mcp::checks::display_verdict(entry);
                let mark = match verdict {
                    "ok" => "✓",
                    "pending" | "started" | "running" | "stop requested" => "…",
                    "external" | "no stop sent" => "–",
                    _ => "✗",
                };
                (mark, format!("{verdict}: {}", entry["detail"].as_str().unwrap_or_default()))
            }
            None if running => ("…", "waiting for a result".to_owned()),
            None => ("?", "no matching tool result recorded".to_owned()),
        };
        let arguments = match (name, args["command"].as_str()) {
            ("bash", Some(command)) => command.to_owned(),
            _ => serde_json::to_string_pretty(&args).unwrap_or_default(),
        };
        blocks.push(Block::Tool {
            key: format!("{chat_id}:{turn}:{index}"),
            title: format!("{}  {mark}", tool_title(name, &args)),
            detail: if result.is_empty() { arguments } else { format!("{arguments}\n\n→ {result}") },
        });
        index += 1;
    }
    if !text.trim().is_empty() {
        blocks.push(Block::Text(text.trim().to_owned()));
    }
    Some(blocks)
}

/// The owner's last message when AssCode did not send it.
fn not_sent(messages: &[chat::Message]) -> Option<String> {
    let [.., yours, reply] = messages else { return None };
    (yours.role == "you" && reply.role == "error" && reply.text.starts_with("Not sent:")).then(|| yours.text.clone())
}

/// Set once the tab builder exists, so tab buttons can call it.
type Rebuild = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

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

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude",
        Provider::OpenAi => "OpenAI",
        Provider::Ollama => "Ollama",
    }
}

fn date(seconds: u64) -> String {
    glib::DateTime::from_unix_local(seconds as i64)
        .ok()
        .and_then(|time| time.format("%b %e, %H:%M").ok())
        .map(|text| text.to_string())
        .unwrap_or_default()
}

/// When a file last changed and how long it is; None while there is no such file.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What the conversation is made of, as it was last read. A long chat is megabytes of text and tool results: only
/// what changed is read again, and nothing at all while nobody writes.
#[derive(Default)]
struct Reading {
    chat: String,
    files: Vec<Stamp>,
    turns: HashMap<u32, Turn>,
}

/// A turn as it was read: its files then, whether it was running, and what it showed.
type Turn = (Vec<Stamp>, bool, Option<Vec<Block>>);

impl Reading {
    /// The conversation, or None when it is as it was the last time.
    fn read(&mut self, store: &Path, chat: &chat::Chat) -> Option<Vec<Block>> {
        if self.chat != chat.id {
            *self = Self { chat: chat.id.clone(), ..Self::default() };
        }
        let folder = store.join("chats").join(&chat.id);
        let running = chat::running(store, &chat.id).is_some();
        let mut files = vec![running.then_some((std::time::UNIX_EPOCH, 0))];
        files.extend(["messages.jsonl", "chat.json"].map(|name| stamp(&folder.join(name))));
        for (_, dir) in chat::turns(store, &chat.id) {
            // With the length first, so that a turn more or less never looks the same.
            files.extend(
                ["stream.txt", "tools.jsonl", asscode_providers::CONTEXT_REPORT, asscode_providers::CHECKING]
                    .into_iter()
                    .chain(["speaker.json", "invocation.txt", "result.json"])
                    .map(|name| stamp(&dir.join(name))),
            );
        }
        if files == self.files {
            return None;
        }
        self.files = files;
        Some(render(store, chat, self))
    }

    /// One turn's text and tool calls, read again only when its own files changed.
    fn turn(&mut self, store: &Path, chat_id: &str, turn: u32, running: bool) -> Option<Vec<Block>> {
        let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
        let files: Vec<Stamp> = ["stream.txt", "tools.jsonl", asscode_providers::CONTEXT_REPORT]
            .iter()
            .map(|name| stamp(&dir.join(name)))
            .collect();
        if let Some((then, was_running, blocks)) = self.turns.get(&turn)
            && *then == files
            && *was_running == running
        {
            return blocks.clone();
        }
        let blocks = turn_blocks(store, chat_id, turn, running);
        self.turns.insert(turn, (files, running, blocks.clone()));
        blocks
    }
}

/// How much of a conversation is laid out at once, in bytes of text (every block counts as 200 more). The rest is a
/// press on "Show earlier messages" away.
const ROOM: usize = 48 * 1024;

fn weight(block: &Block) -> usize {
    200 + match block {
        Block::Name(text) | Block::Speaker(text, _) | Block::Text(text) | Block::Literal(text) => text.len(),
        Block::Tool { .. } => 0,
    }
}

/// Where to start so that about `ROOM` is shown up to the end: at a message, unless that one alone is far too long.
fn window_start(talk: &[Block]) -> usize {
    let (mut start, mut size) = (talk.len(), 0);
    while start > 0 && size < ROOM {
        start -= 1;
        size += weight(&talk[start]);
    }
    let speaks = |block: &Block| matches!(block, Block::Name(_) | Block::Speaker(..));
    let mut message = start;
    while message > 0 && !speaks(&talk[message]) && size < ROOM * 2 {
        message -= 1;
        size += weight(&talk[message]);
    }
    match talk.get(message) {
        Some(block) if !speaks(block) => {
            // What the owner wrote is one block: its name comes along.
            if matches!(talk[start], Block::Literal(_)) { start.saturating_sub(1) } else { start }
        }
        _ => message,
    }
}

/// Who said what, and the model's tool calls where they happened.
fn render(store: &Path, chat: &chat::Chat, reading: &mut Reading) -> Vec<Block> {
    let model = provider_name(chat.provider);
    let mut blocks = Vec::new();
    for message in chat::messages(store, &chat.id) {
        let name = match message.role.as_str() {
            "you" => "You",
            "steer" => "You · correction",
            "model" => model,
            "cut" => "Answer so far (cut off)",
            _ => "AssCode",
        };
        debug_assert_eq!(is_owner(name), matches!(message.role.as_str(), "you" | "steer"));
        if message.role == "model"
            && let Some(n) = message.turn
        {
            let (p, role, tip) = chat::review::speaker(store, chat, n);
            blocks.push(Block::Speaker(format!("{} · Agent {}", reviewer::title(p), role + 1), tip));
        } else {
            blocks.push(Block::Name(name.to_owned()));
        }
        // A model's answer is shown as the turn happened (text and tool calls in order); the saved answer is the end
        // of that stream. Older turns without a stream show the answer alone.
        let turn = message
            .turn
            .filter(|_| message.role == "model")
            .and_then(|turn| reading.turn(store, &chat.id, turn, false));
        match turn {
            Some(turn) => {
                let streamed: String = turn
                    .iter()
                    .filter_map(|block| if let Block::Text(text) = block { Some(text.as_str()) } else { None })
                    .collect();
                let answer = message.text.trim();
                let start: String = answer.chars().take(200).collect();
                blocks.extend(turn);
                if !answer.is_empty() && !streamed.contains(start.trim()) {
                    blocks.push(Block::Text(answer.to_owned()));
                }
            }
            None if message.role == "model" => blocks.push(Block::Text(message.text.clone())),
            None => blocks.push(Block::Literal(message.text.trim_end().to_owned())),
        }
    }
    // The answer being written looks exactly as it will when finished (the "answering" note is next to Send), so
    // nothing is redrawn when the turn ends.
    if chat::running(store, &chat.id).is_some() {
        let last = chat::turns(store, &chat.id).pop();
        // Before the first answer of a new version: what it is waiting for.
        if let Some(note) =
            last.as_ref().and_then(|(_, dir)| std::fs::read_to_string(dir.join(asscode_providers::CHECKING)).ok())
        {
            blocks.push(Block::Name("AssCode".to_owned()));
            blocks.push(Block::Text(note));
        }
        let live =
            last.as_ref().and_then(|(number, _)| reading.turn(store, &chat.id, *number, true)).unwrap_or_default();
        if !live.is_empty() {
            if let Some((n, _)) = last {
                let (p, role, tip) = chat::review::speaker(store, chat, n);
                blocks.push(Block::Speaker(format!("{} · Agent {}", reviewer::title(p), role + 1), tip));
            }
            blocks.extend(live);
        }
    }
    blocks
}

/// The names over what the owner wrote.
fn is_owner(name: &str) -> bool {
    matches!(name, "You" | "You · correction")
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

pub fn build(
    store: PathBuf,
    parent: gtk::ApplicationWindow,
    providers: Rc<RefCell<Vec<Status>>>,
    away: Rc<RefCell<Vec<Status>>>,
    gate: crate::sign_in::Gate,
    policy: Rc<dyn Fn() -> Option<PathBuf>>,
    notice: gtk::Label,
) -> ChatPage {
    let state = Rc::new(RefCell::new(State::default()));
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    inner.set_margin_top(10);
    inner.set_margin_bottom(10);
    inner.set_margin_start(10);
    inner.set_margin_end(10);
    inner.set_vexpand(true);
    root.append(&inner);

    // Tabs, New chat, Open chat.
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    // min content width 0: the row may be narrower than its tabs; a longer row scrolls instead of pushing the buttons.
    let tab_scroll = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .min_content_width(0)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hscrollbar_policy(gtk::PolicyType::External)
        .build();
    let tab_strip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tab_strip.set_widget_name("chat-tabs");
    tab_scroll.set_child(Some(&tab_strip));
    // The scrollbar sits in its own row under the tabs and shows only while they overflow, so it never covers a tab.
    let tab_bar = gtk::Scrollbar::new(gtk::Orientation::Horizontal, Some(&tab_scroll.hadjustment()));
    tab_bar.set_widget_name("chat-tabs-bar");
    // A scrolled holder keeps the bar's own width out of the row's size; the holder is hidden with the bar.
    let tab_bar_row = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .build();
    tab_bar_row.set_child(Some(&tab_bar));
    tab_bar_row.set_visible(false);
    {
        let bar = tab_bar.clone();
        let row = tab_bar_row.clone();
        tab_scroll.hadjustment().connect_notify_local(None, move |adj, _| {
            let overflow = adj.upper() > adj.page_size() + 1.0;
            row.set_visible(overflow);
            bar.set_visible(overflow);
        });
    }
    let tab_column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    tab_column.set_hexpand(true);
    tab_column.append(&tab_scroll);
    tab_column.append(&tab_bar_row);
    let new_chat = icon_button("list-add-symbolic", "New chat in a new tab");
    new_chat.set_widget_name("new-chat");
    new_chat.add_css_class("suggested-action");
    let past = gtk::StringList::new(&["Open chat…"]);
    let open_chat = gtk::DropDown::builder().model(&past).build();
    open_chat.set_widget_name("open-chat");
    open_chat.set_tooltip_text(Some("Every chat you have had, newest first; pick one to open it in a tab"));
    // The two buttons take their natural width in their own box; only the tab column gives way when the row is full.
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.append(&new_chat);
    actions.append(&open_chat);
    top.append(&tab_column);
    inner.append(&top);
    // The active session's full title, on its own line above the chat.
    let title_line = gtk::Label::new(None);
    title_line.set_widget_name("chat-title");
    title_line.set_xalign(0.0);
    title_line.set_ellipsize(pango::EllipsizeMode::End);
    title_line.set_max_width_chars(48);
    let bold = pango::AttrList::new();
    bold.insert(pango::AttrInt::new_weight(pango::Weight::Semibold));
    title_line.set_attributes(Some(&bold));
    // The title row: the session title, and the New chat and Open chat buttons on the right.
    let title_row = crate::fit::row(6);
    title_line.set_hexpand(true);
    title_row.append(&title_line);
    title_row.append(&actions);
    inner.append(&title_row);

    // Setup for a new chat (provider, model, tools); a fixed description once the chat has started.
    let setup = crate::fit::row(7);
    let provider_names = gtk::StringList::new(&["Choose a provider…"]);
    let provider_pick = gtk::DropDown::builder().model(&provider_names).build();
    provider_pick.set_widget_name("chat-provider");
    let model_names = gtk::StringList::new(&[]);
    let model_pick = gtk::DropDown::builder().model(&model_names).build();
    model_pick.set_widget_name("chat-model");
    let use_tools = gtk::CheckButton::with_label("Let it use AssCode tools");
    use_tools.set_widget_name("chat-tools");
    for (caption, widget) in [
        ("Provider", provider_pick.clone().upcast::<gtk::Widget>()),
        ("Model", model_pick.clone().upcast::<gtk::Widget>()),
    ] {
        let field = gtk::Box::new(gtk::Orientation::Vertical, 2);
        field.append(&label(caption, "muted"));
        field.append(&widget);
        setup.append(&field);
    }
    use_tools.set_valign(gtk::Align::End);
    setup.append(&use_tools);
    let route_note = label("", "muted");
    route_note.set_widget_name("chat-route");
    route_note.set_wrap(true);
    route_note.set_visible(false);
    let selection = gtk::Box::new(gtk::Orientation::Vertical, 4);
    selection.append(&setup);
    selection.append(&route_note);
    inner.append(&selection);
    let about = label("", "muted");
    about.set_widget_name("chat-about");
    about.set_xalign(0.0);
    about.set_max_width_chars(72);
    about.set_ellipsize(pango::EllipsizeMode::End);
    inner.append(&about);
    let tools = tool_tree::ToolTree::new();
    inner.append(&tools.root);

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
        let (to_end, asked) = (Rc::clone(&end), Rc::clone(&state));
        skip.connect_clicked(move |_| to_end.skip());
        earlier.connect_clicked(move |_| asked.borrow_mut().earlier = true);
        let (state, skip, earlier) = (Rc::clone(&state), skip.clone(), earlier.clone());
        end.watch(move |place, at_end| {
            skip.set_visible(!at_end && place.upper() - place.page_size() - place.value() > 24.);
            earlier.set_visible(state.borrow().first > 0 && place.value() < 60.);
        });
    }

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
    let tray = attachments::Tray::new(&state, &notice, &parent, &inner, composer.widget(), &input);
    let actions = crate::fit::row(6);
    // Icon-only buttons: each tooltip says what the button does, and it is the accessible name too.
    let send = icon_button("mail-send-symbolic", "Send (Ctrl+Enter)");
    send.set_widget_name("chat-send");
    send.add_css_class("suggested-action");
    let stop = icon_button("media-playback-stop-symbolic", "Stop the answer");
    stop.set_widget_name("chat-stop");
    let recover = icon_button("document-open-symbolic", "Load the queued messages back into the box");
    recover.set_visible(false);
    let changes = gtk::ToggleButton::new();
    changes.set_child(Some(&gtk::Image::from_icon_name("view-dual-symbolic")));
    changes.set_tooltip_text(Some("Show file changes"));
    changes.set_widget_name("chat-changes");
    let review = icon_button("go-next-symbolic", "Next agent: hand this chat to a fresh agent");
    review.set_widget_name("chat-review");
    let evidence = icon_button(
        "x-office-document-symbolic",
        "The whole chat with tool calls and tracked changes as one HTML page, opened in your browser",
    );
    evidence.set_widget_name("chat-evidence");
    let videos = icon_button("video-x-generic-symbolic", "Play the videos this chat made in your system video player");
    videos.set_widget_name("chat-videos");
    let undo = icon_button("edit-undo-symbolic", "Undo file changes");
    undo.set_widget_name("chat-undo");
    undo.add_css_class("destructive-action");
    let hint = label("Ctrl+Enter sends.", "muted");
    hint.set_widget_name("chat-hint");
    // While this chat answers, a spinner stands beside the status words.
    let working = gtk::Spinner::new();
    working.set_widget_name("chat-working");
    working.set_visible(false);
    let status = gtk::Overlay::new();
    status.set_widget_name("chat-status");
    status.set_hexpand(true);
    status.set_valign(gtk::Align::Center);
    hint.set_hexpand(true);
    let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    status_row.append(&working);
    status_row.append(&hint);
    status.set_child(Some(&status_row));
    for widget in [
        send.upcast_ref::<gtk::Widget>(),
        stop.upcast_ref(),
        recover.upcast_ref(),
        changes.upcast_ref(),
        evidence.upcast_ref(),
        review.upcast_ref(),
        videos.upcast_ref(),
        undo.upcast_ref(),
        status.upcast_ref(),
    ] {
        actions.append(widget);
    }
    inner.append(&actions);

    let active_chat = {
        let state = Rc::clone(&state);
        move || match state.borrow().active.clone() {
            Some(Tab::Chat(id)) => Some(id),
            _ => None,
        }
    };

    // Models of the chosen provider.
    let show_models = {
        let providers = Rc::clone(&providers);
        let model_names = model_names.clone();
        let provider_pick = provider_pick.clone();
        let use_tools = use_tools.clone();
        let policy = Rc::clone(&policy);
        move || {
            let providers = providers.borrow();
            model_names.splice(0, model_names.n_items(), &[]);
            let status = provider_pick.selected().checked_sub(1).and_then(|index| providers.get(index as usize));
            if let Some(status) = status {
                for index in 0..status.models.len() {
                    model_names.append(&status.model_label(index));
                }
            }
            let ollama = status.is_some_and(|status| Provider::parse(&status.provider).ok() == Some(Provider::Ollama));
            let folder = policy();
            use_tools.set_sensitive(folder.is_some());
            // On whenever an open policy has a folder; the owner can untick it.
            use_tools.set_active(folder.is_some());
            use_tools.set_label(Some(&match &folder {
                None => "Let it use AssCode tools (first add a folder on the Folders page)".to_owned(),
                Some(path) => {
                    let workspace = asscode_policy::profile::Profile::load(path)
                        .map(|(profile, _)| profile.describe())
                        .unwrap_or_else(|_| path.display().to_string());
                    // Local models get the file, search, shell and memory tools (no web, images or background jobs).
                    let which = if ollama { "file and shell tools" } else { "tools" };
                    format!("Let it use AssCode {which} in {workspace}")
                }
            }));
        }
    };
    {
        let providers = providers.clone();
        let provider = provider_pick.clone();
        let tools = use_tools.clone();
        let policy = policy.clone();
        model_pick.connect_selected_notify(move |pick| {
            let list=providers.borrow();
            let choice=provider.selected().checked_sub(1).and_then(|n|list.get(n as usize)).filter(|s|s.provider=="ollama").and_then(|s|s.models.get(pick.selected() as usize));
            route_note.set_visible(choice.is_some());
            if let Some(choice)=choice {
                let limited=asscode_providers::local::limited(Some(choice));
                tools.set_sensitive(!limited && policy().is_some());
                if limited {tools.set_active(false)}
                route_note.set_text(if choice.starts_with("web|") {"Local inference. Public searches and fetched URLs leave this PC only when web is enabled and qualified."} else if choice.starts_with("network|") {"Network server. Privacy and cost depend on the configured endpoint."} else if choice.starts_with("launch|") {"Answer only. One guard launch per turn. Internal request count unknown."} else if limited {"Answer only. At most one local request per turn. No tools, retries or automatic review."} else {"Local agent · multiple requests allowed · web and network shell off"});
            }
        });
    }
    let refresh_providers: Rc<dyn Fn()> = {
        let providers = Rc::clone(&providers);
        let away = Rc::clone(&away);
        let provider_names = provider_names.clone();
        let provider_pick = provider_pick.clone();
        let show_models = show_models.clone();
        Rc::new(move || {
            let mut names: Vec<String> = providers.borrow().iter().map(|status| status.label.clone()).collect();
            // Claude and Codex are offered before they are set up, too: choosing one leads to its sign-in.
            names.extend(away.borrow().iter().map(|status| format!("{} (not signed in yet)", status.label)));
            let previous = provider_pick.selected();
            let mut items = vec![if names.is_empty() { "No provider found" } else { "Choose a provider…" }];
            items.extend(names.iter().map(String::as_str));
            provider_names.splice(0, provider_names.n_items(), &items);
            provider_pick.set_selected(if (previous as usize) <= names.len() { previous } else { 0 });
            show_models();
        })
    };
    let models = show_models.clone();
    provider_pick.connect_selected_notify(move |_| models());

    // Flush even when the window closes immediately after a drop or keystroke.
    {
        let (state, buffer, store, notice) = (state.clone(), input.buffer(), store.clone(), notice.clone());
        parent.connect_close_request(move |_| {
            if let Err(e) = state.borrow_mut().flush(&store, &buffer) {
                notice.set_text(&format!("Could not save draft: {e}"));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    // Tabs and the "Open chat" list from the state and the chats on disk.
    let rebuild: Rebuild = Rc::default();
    let rebuild_tabs: Rc<dyn Fn()> = {
        let tray = tray.clone();
        let input = input.clone();
        let notice = notice.clone();
        let state = Rc::clone(&state);
        let store = store.clone();
        let tab_strip = tab_strip.clone();
        let title_line = title_line.clone();
        let past = past.clone();
        let open_chat = open_chat.clone();
        let rebuild = Rc::clone(&rebuild);
        let selection = selection.clone();
        let about = about.clone();
        let show_models = show_models.clone();
        Rc::new(move || {
            let switched = state.borrow_mut().switch_input(&store, &input.buffer());
            if let Err(e) = switched {
                notice.set_text(&format!("Could not change draft: {e}"));
                let mut s = state.borrow_mut();
                s.active = s.editing.clone();
                if let Some(tab) = s.active.clone()
                    && !s.tabs.contains(&tab)
                {
                    s.tabs.push(tab);
                }
            }
            input.set_editable(state.borrow().active.is_some());
            tray.render();
            while let Some(child) = tab_strip.first_child() {
                tab_strip.remove(&child);
            }
            let (tabs, active) = {
                let state = state.borrow();
                (state.tabs.clone(), state.active.clone())
            };
            let ids: Vec<String> =
                tabs.iter().filter_map(|tab| if let Tab::Chat(id) = tab { Some(id.clone()) } else { None }).collect();
            if let Err(e) = chat::save_tabs(&store, &ids)
                .and_then(|_| chat::save_focus(&store, active.as_ref().map(|t| t.id().unwrap_or(""))))
            {
                notice.set_text(&format!("Could not save chat tabs: {e}"));
            }
            for tab in &tabs {
                let title = match tab {
                    Tab::Draft => "New chat".to_owned(),
                    Tab::Chat(id) => {
                        chat::load(&store, id).map(|chat| chat.title).unwrap_or_else(|_| "Missing chat".into())
                    }
                };
                let working = match tab {
                    Tab::Chat(id) => chat::running(&store, id).is_some(),
                    Tab::Draft => false,
                };
                // A browser-style tab: a small square. A spinner shows while its chat answers, hover reads the title,
                // middle click closes it, right click shows the x and a second right click on it closes the tab.
                let button = gtk::ToggleButton::new();
                button.add_css_class("browser-tab");
                button.set_size_request(34, 32);
                button.set_tooltip_text(Some(&title));
                button.set_active(active.as_ref() == Some(tab));
                button.set_widget_name("chat-tab");
                let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                let icon = gtk::Image::from_icon_name("chat-message-new-symbolic");
                icon.set_visible(!working);
                let spinner = gtk::Spinner::new();
                spinner.set_spinning(working);
                spinner.set_visible(working);
                face.append(&icon);
                face.append(&spinner);
                button.set_child(Some(&face));
                let close = gtk::Button::from_icon_name("window-close-symbolic");
                close.add_css_class("flat");
                close.set_tooltip_text(Some("Close this tab (the chat is kept; reopen it from Open chat…)"));
                close.set_visible(false);
                let pair = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                pair.append(&button);
                pair.append(&close);
                tab_strip.append(&pair);
                let pick = tab.clone();
                let chosen_state = Rc::clone(&state);
                let again = Rc::clone(&rebuild);
                button.connect_clicked(move |_| {
                    chosen_state.borrow_mut().active = Some(pick.clone());
                    chosen_state.borrow_mut().shown = None;
                    if let Some(rebuild) = again.borrow().clone() {
                        rebuild();
                    }
                });
                let gone = tab.clone();
                let closing_state = Rc::clone(&state);
                let again = Rc::clone(&rebuild);
                let close_now: Rc<dyn Fn()> = Rc::new(move || {
                    {
                        let mut state = closing_state.borrow_mut();
                        let index = state.tabs.iter().position(|tab| *tab == gone);
                        state.tabs.retain(|tab| *tab != gone);
                        if state.active.as_ref() == Some(&gone) {
                            let next = index
                                .and_then(|index| state.tabs.get(index.saturating_sub(1)).cloned())
                                .or_else(|| state.tabs.first().cloned());
                            state.active = next;
                        }
                        state.shown = None;
                    }
                    if let Some(rebuild) = again.borrow().clone() {
                        rebuild();
                    }
                });
                let by_close = Rc::clone(&close_now);
                close.connect_clicked(move |_| by_close());
                let by_middle = Rc::clone(&close_now);
                let middle = gtk::GestureClick::new();
                middle.set_button(2);
                middle.connect_pressed(move |_, _, _, _| by_middle());
                pair.add_controller(middle);
                let by_right = Rc::clone(&close_now);
                let shown_close = close.clone();
                let right = gtk::GestureClick::new();
                right.set_button(3);
                right.connect_pressed(move |_, _, _, _| {
                    if shown_close.is_visible() {
                        by_right();
                    } else {
                        shown_close.set_visible(true);
                    }
                });
                pair.add_controller(right);
            }
            title_line.set_text(&match &active {
                Some(Tab::Draft) => "New chat".to_owned(),
                Some(Tab::Chat(id)) => {
                    chat::load(&store, id).map(|chat| chat.title).unwrap_or_else(|_| "Missing chat".into())
                }
                None => String::new(),
            });
            let chats = chat::list(&store);
            let mut items = vec!["Open chat…".to_owned()];
            items.extend(
                chats
                    .iter()
                    .map(|chat| format!("{} — {} · {}", chat.title, provider_name(chat.provider), date(chat.updated))),
            );
            let items: Vec<&str> = items.iter().map(String::as_str).collect();
            past.splice(0, past.n_items(), &items);
            open_chat.set_selected(0);
            // The setup row is for a chat that has not started; a started chat shows what it is fixed to.
            let started = match &active {
                Some(Tab::Chat(id)) => chat::load(&store, id).ok(),
                _ => None,
            };
            selection.set_visible(matches!(active, Some(Tab::Draft)));
            let line = match (&active, &started) {
                (None, _) => "No chat open. Press + New chat, or pick an earlier one from Open chat….".to_owned(),
                (Some(Tab::Draft), _) => "Pick who to talk to, then write your first message. The provider and tools stay fixed for this chat; \
                    older messages may be shortened to fit."
                    .to_owned(),
                (Some(Tab::Chat(_)), Some(chat)) => {
                    let model = chat.model.as_deref().unwrap_or("default model");
                    let tools = match &chat.policy {
                        Some(path) => asscode_policy::profile::Profile::load(path)
                            .map(|(profile, _)| format!("AssCode tools in {}", profile.describe()))
                            .unwrap_or_else(|_| "AssCode tools (its policy can no longer be read)".into()),
                        None => "no tools".into(),
                    };
                    // The exact model the CLI reported on the latest answer, when it says.
                    let used = std::fs::read_dir(store.join("chats").join(&chat.id).join("turns"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|entry| Some((entry.file_name().to_str()?.parse::<u32>().ok()?, entry.path())))
                        .max()
                        .and_then(|(_, turn)| std::fs::read(turn.join("result.json")).ok())
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                        .and_then(|result| result["model_used"].as_str().map(String::from));
                    let model = match used {
                        Some(used) => format!("{model} ({used})"),
                        None => model.to_owned(),
                    };
                    format!("{} · {model} · {tools} · started {}", provider_name(chat.provider), date(chat.created))
                }
                (Some(Tab::Chat(_)), None) => "This chat can no longer be read.".to_owned(),
            };
            // The line is cut with "…" when it is long; the whole line is in the tooltip.
            about.set_text(&line);
            about.set_tooltip_text(Some(&line));
            if matches!(active, Some(Tab::Draft)) {
                show_models();
            }
        })
    };
    *rebuild.borrow_mut() = Some(Rc::clone(&rebuild_tabs));

    // Chats made elsewhere (another window, a test) show up whenever the page is shown.
    {
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        root.connect_map(move |_| rebuild_tabs());
    }
    // A chat that starts or stops answering changes its tab's spinner: the tabs are rebuilt only when that changes.
    {
        let state = Rc::clone(&state);
        let store = store.clone();
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        let last = Rc::new(RefCell::new(String::new()));
        let root_weak = root.downgrade();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if root_weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            let now: String = state
                .borrow()
                .tabs
                .iter()
                .filter_map(|tab| tab.id())
                .map(|id| if chat::running(&store, id).is_some() { '1' } else { '0' })
                .collect();
            if *last.borrow() != now {
                *last.borrow_mut() = now;
                rebuild_tabs();
            }
            glib::ControlFlow::Continue
        });
    }
    // Restore the tabs that were open last time.
    {
        let mut state = state.borrow_mut();
        state.tabs = chat::open_tabs(&store).into_iter().map(Tab::Chat).collect();
        let focus = chat::focus(&store);
        if store.join("chats/new-draft.json").is_file() && focus.as_deref() != Some("closed") {
            state.tabs.push(Tab::Draft);
        }
        state.active = state
            .tabs
            .iter()
            .find(|tab| Some(tab.id().unwrap_or("")) == focus.as_deref())
            .cloned()
            .or_else(|| state.tabs.first().cloned());
    }
    rebuild_tabs();

    {
        let state = Rc::clone(&state);
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        let provider_pick = provider_pick.clone();
        let input = input.clone();
        let use_tools = use_tools.clone();
        new_chat.connect_clicked(move |_| {
            {
                let mut state = state.borrow_mut();
                if !state.tabs.contains(&Tab::Draft) {
                    state.tabs.push(Tab::Draft);
                }
                state.active = Some(Tab::Draft);
                state.shown = None;
            }
            provider_pick.set_selected(0);
            rebuild_tabs();
            // Tools on by default whenever a policy is open (show_models has just set what is possible).
            use_tools.set_active(use_tools.is_sensitive());
            input.grab_focus();
        });
    }
    {
        let state = Rc::clone(&state);
        let store = store.clone();
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        open_chat.connect_selected_notify(move |pick| {
            let index = pick.selected();
            if index == 0 {
                return;
            }
            let Some(chosen) = chat::list(&store).get(index as usize - 1).map(|chat| chat.id.clone()) else { return };
            {
                let mut state = state.borrow_mut();
                let tab = Tab::Chat(chosen);
                if !state.tabs.contains(&tab) {
                    state.tabs.push(tab.clone());
                }
                state.active = Some(tab);
                state.shown = None;
            }
            // Rebuilding resets this list, so do it after the selection signal has finished.
            let rebuild_tabs = Rc::clone(&rebuild_tabs);
            glib::idle_add_local_once(move || rebuild_tabs());
        });
    }

    // `fresh`: a provider that was set up since the list was made.
    let deliver: Rc<dyn Fn(Option<Status>)> = {
        let state = Rc::clone(&state);
        let store = store.clone();
        let providers = Rc::clone(&providers);
        let provider_pick = provider_pick.clone();
        let model_pick = model_pick.clone();
        let use_tools = use_tools.clone();
        let policy = Rc::clone(&policy);
        let input = input.clone();
        let notice = notice.clone();
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        Rc::new(move |fresh: Option<Status>| {
            let buffer = input.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
            if text.trim().is_empty() && state.borrow().files().is_empty() {
                return;
            }
            let active = state.borrow().active.clone();
            let id = match active {
                None => {
                    notice.set_text("Press + New chat first.");
                    return;
                }
                Some(Tab::Chat(id)) => id,
                Some(Tab::Draft) => {
                    let providers = providers.borrow();
                    let picked = provider_pick.selected().checked_sub(1);
                    let Some(status) = picked.and_then(|index| providers.get(index as usize)).or(fresh.as_ref()) else {
                        notice.set_text("Choose who to talk to first.");
                        provider_pick.emit_by_name::<()>("activate", &[]);
                        return;
                    };
                    let model = status.models.get(model_pick.selected() as usize).cloned();
                    let tools = if use_tools.is_active() { policy() } else { None };
                    let Ok(provider) = Provider::parse(&status.provider) else {
                        notice.set_text("Unknown provider.");
                        return;
                    };
                    if let Err(error) = chat::attachment::validate(state.borrow().files(), provider) {
                        notice.set_text(&error.to_string());
                        return;
                    }
                    match chat::create(&store, provider, model, tools) {
                        Ok(made) => {
                            let mut state = state.borrow_mut();
                            let tab = Tab::Chat(made.id.clone());
                            if let Some(slot) = state.tabs.iter_mut().find(|tab| **tab == Tab::Draft) {
                                *slot = tab.clone();
                            } else {
                                state.tabs.push(tab.clone());
                            }
                            if let Some(files) = state.files.remove(&Tab::Draft) {
                                state.files.insert(tab.clone(), files);
                            }
                            state.editing = Some(tab.clone());
                            state.active = Some(tab);
                            state.files_changed = true;
                            if let Err(e) = state
                                .flush(&store, &buffer)
                                .and_then(|_| chat::attachment::save_draft(&store, None, "", &[]))
                            {
                                notice.set_text(&format!("Could not transfer draft: {e}"));
                                drop(state);
                                rebuild_tabs();
                                return;
                            }
                            made.id
                        }
                        Err(error) => {
                            notice.set_text(&format!("Could not start the chat: {error:#}"));
                            return;
                        }
                    }
                }
            };
            let prepared = chat::send_files(&store, &id, &text, state.borrow().files());
            let turn = match prepared {
                Ok(turn) => turn,
                Err(error) => {
                    notice.set_text(&format!("{error:#}"));
                    rebuild_tabs();
                    return;
                }
            };
            let worker = spawn_worker(&store, &id, turn);
            match worker {
                Ok(child) => {
                    let mut s = state.borrow_mut();
                    if let Some(files) = s.files.remove(&Tab::Chat(id.clone()))
                        && !files.is_empty()
                    {
                        s.sent_files.insert(id.clone(), (text.clone(), files));
                    }
                    s.workers.insert(id.clone(), child);
                    drop(s);
                    buffer.set_text("");
                    let mut s = state.borrow_mut();
                    s.files_changed = true;
                    match s.flush(&store, &buffer) {
                        Ok(()) => notice.set_text("Sent."),
                        Err(e) => notice.set_text(&format!("Sent. Could not clear draft: {e}")),
                    }
                }
                Err(error) => {
                    let _ = chat::note(&store, &id, &format!("Could not start the turn: {error:#}"));
                }
            }
            state.borrow_mut().shown = None;
            rebuild_tabs();
        })
    };
    {
        let (state, store, input, notice, tray) =
            (state.clone(), store.clone(), input.clone(), notice.clone(), tray.clone());
        recover.connect_clicked(move |_| {
            let Some(Tab::Chat(id)) = state.borrow().active.clone() else { return };
            if !tray.ready() || input.buffer().char_count() != 0 || !state.borrow().files().is_empty() {
                notice.set_text("Clear or send the current draft first.");
                return;
            }
            match chat::recover_queued(&store, &id) {
                Ok((text, files)) => {
                    state.borrow_mut().files.insert(Tab::Chat(id), files);
                    input.buffer().set_text(&text);
                    tray.render();
                    notice.set_text("Loaded one queued message for review.");
                }
                Err(e) => notice.set_text(&e.to_string()),
            }
        });
    }
    // Claude and Codex must be installed and signed in before anything is sent; if not, the owner is asked to do that
    // now, and what they wrote stays in the box.
    let deferred_tray = tray.clone();
    let do_send: Rc<dyn Fn()> = {
        let (state, store, providers, away) =
            (Rc::clone(&state), store.clone(), Rc::clone(&providers), Rc::clone(&away));
        let (provider_pick, input, notice) = (provider_pick.clone(), input.clone(), notice.clone());
        Rc::new(move || {
            let buffer = input.buffer();
            if state.borrow().editing != state.borrow().active || !tray.ready() {
                return;
            }
            if buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).trim().is_empty()
                && state.borrow().files().is_empty()
            {
                return;
            }
            let active = state.borrow().active.clone();
            if let Some(Tab::Chat(id)) = &active {
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                let response = chat::submit_busy(&store, id, &text, state.borrow().files());
                match response {
                    Ok(Some(status)) => {
                        buffer.set_text("");
                        let mut s = state.borrow_mut();
                        s.files.remove(&Tab::Chat(id.clone()));
                        s.files_changed = true;
                        match s.flush(&store, &buffer) {
                            Ok(()) => notice.set_text(status),
                            Err(e) => notice.set_text(&format!("Accepted. Could not clear draft: {e}")),
                        }
                        drop(s);
                        tray.render();
                        return;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        notice.set_text(&format!("{e:#}"));
                        return;
                    }
                }
            }
            let provider = match &active {
                Some(Tab::Chat(id)) => chat::load(&store, id).ok().map(|chat| chat.provider),
                Some(Tab::Draft) => provider_pick.selected().checked_sub(1).and_then(|index| {
                    let (providers, away) = (providers.borrow(), away.borrow());
                    let status = providers.iter().chain(away.iter()).nth(index as usize)?;
                    Provider::parse(&status.provider).ok()
                }),
                None => None,
            };
            let Some(provider) = provider else { return deliver(None) };
            let (state, deliver) = (Rc::clone(&state), Rc::clone(&deliver));
            let asked = gate.check(provider, move |status| {
                // Only when the owner is still where they pressed Send.
                if state.borrow().active == active {
                    deliver(status);
                }
            });
            if asked {
                notice.set_text("");
            }
        })
    };
    let do_send: Rc<dyn Fn()> = {
        let (state, input, notice) = (state.clone(), input.clone(), notice.clone());
        let waiting = Rc::new(Cell::new(false));
        Rc::new(move || {
            if waiting.get() {
                return;
            }
            if !deferred_tray.loading() {
                do_send();
                return;
            }
            waiting.set(true);
            notice.set_text("Sending when the attachment is ready…");
            let (tray, state, send, waiting, notice) =
                (deferred_tray.clone(), state.clone(), do_send.clone(), waiting.clone(), notice.clone());
            let tab = state.borrow().active.clone();
            let epoch = state.borrow().epoch;
            let revision = tray.revision();
            let buffer = input.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            glib::timeout_add_local(Duration::from_millis(40), move || {
                if tray.loading() {
                    return glib::ControlFlow::Continue;
                }
                waiting.set(false);
                if state.borrow().active == tab
                    && state.borrow().epoch == epoch
                    && tray.revision() == revision
                    && !tray.failed()
                {
                    if buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) == text {
                        send();
                    } else {
                        notice.set_text("Draft changed. Review and send again.");
                    }
                }
                glib::ControlFlow::Break
            });
        })
    };
    let sending = Rc::clone(&do_send);
    send.connect_clicked(move |_| sending());
    let keys = gtk::EventControllerKey::new();
    let sending = Rc::clone(&do_send);
    keys.set_name(Some("chat-send-keys"));
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK)
            && matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter)
        {
            sending();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    input.add_controller(keys);

    {
        let state = Rc::clone(&state);
        let store = store.clone();
        let active_chat = active_chat.clone();
        let notice = notice.clone();
        stop.connect_clicked(move |_| {
            let Some(id) = active_chat() else { return };
            let Some(mut child) = state.borrow_mut().workers.remove(&id) else {
                notice.set_text("That answer was started by another window; it will finish on its own.");
                return;
            };
            // The worker leads its own process group: end the turn and the CLI it started.
            let group = child.id() as i32;
            unsafe {
                libc::killpg(group, libc::SIGTERM);
            }
            let _ = child.wait();
            // Also clears the worker's marker, so the turn does not look cut off and is not continued.
            let _ = chat::stopped(&store, &id);
            state.borrow_mut().shown = None;
        });
    }
    {
        let state = Rc::clone(&state);
        changes.connect_toggled(move |button| {
            let mut state = state.borrow_mut();
            state.showing_changes = button.is_active();
            state.shown = None;
        });
    }
    {
        let store = store.clone();
        let active_chat = active_chat.clone();
        let notice = notice.clone();
        let state = Rc::clone(&state);
        let parent = parent.clone();
        undo.connect_clicked(move |_| {
            let Some(id) = active_chat() else { return };
            let count = chat::undoable(&store, &id);
            let dialog = gtk::AlertDialog::builder()
                .modal(true)
                .message(format!("Undo {count} tracked file change(s) made in this chat?"))
                .detail(
                    "Files are put back exactly as they were before the model changed them, and files it created are removed. \
                     If you edited any of them since, nothing is undone and you are told which file.",
                )
                .buttons(["Cancel", "Undo changes"])
                .cancel_button(0)
                .default_button(0)
                .build();
            let store = store.clone();
            let notice = notice.clone();
            let state = Rc::clone(&state);
            dialog.choose(Some(&parent), gio::Cancellable::NONE, move |choice| {
                if choice == Ok(1) {
                    notice.set_text(&match chat::undo(&store, &id) {
                        Ok(report) => format!("Undone: {} restored, {} removed.", report.restored.len(), report.removed.len()),
                        Err(error) => format!("Nothing was undone: {error:#}"),
                    });
                    state.borrow_mut().shown = None;
                }
            });
        });
    }

    {
        let store = store.clone();
        let active_chat = active_chat.clone();
        let notice = notice.clone();
        evidence.connect_clicked(move |_| {
            let Some(id) = active_chat() else { return };
            notice.set_text(&match asscode_core::evidence::chat_page(&store, &id)
                .and_then(|page| crate::ui::open_in_browser(&page))
            {
                Ok(text) => text,
                Err(error) => format!("{error:#}"),
            });
        });
    }

    {
        let store = store.clone();
        let active_chat = active_chat.clone();
        let notice = notice.clone();
        videos.connect_clicked(move |_| {
            let Some(id) = active_chat() else { return };
            notice.set_text(&match crate::ui::open_videos(&asscode_core::evidence::videos(&store, &id)) {
                Ok(text) => text,
                Err(error) => format!("{error:#}"),
            });
        });
    }

    // Keep the view current: stream the running answer, pick up finished ones, reap finished workers.
    {
        let state = Rc::clone(&state);
        let store = store.clone();
        let view = view.clone();
        let transcript = transcript.clone();
        let follow = follow.clone();
        let mut replying = None;
        let mut reading = Reading::default();
        // The saved copies the shown diffs were made from.
        let mut diffed = Vec::new();
        // The chat whose finished answer was already scrolled to; its worker can end a little later.
        let mut settled: Option<String> = None;
        let (send, stop, undo, changes, evidence, videos) =
            (send.clone(), stop.clone(), undo.clone(), changes.clone(), evidence.clone(), videos.clone());
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        let input = input.clone();
        let root_weak = root.downgrade();
        let notice = notice.clone();
        let (page, tools, composer) = (inner.downgrade(), tools.clone(), composer.clone());
        let mut named: Option<(String, String)> = None;
        // Answers cut off by a logout, a restart or a crash are continued once the window has settled.
        let mut resume_at = std::env::var_os("ASSCODE_NO_CONTINUE").is_none().then(|| Instant::now() + CONTINUE_AFTER);
        glib::timeout_add_local(Duration::from_millis(350), move || {
            let Some(root) = root_weak.upgrade() else { return glib::ControlFlow::Break };
            let mut finished = false;
            let mut ended = Vec::new();
            state.borrow_mut().workers.retain(|id, child| match child.try_wait() {
                Ok(Some(_)) | Err(_) => {
                    finished = true;
                    ended.push(id.clone());
                    false
                }
                Ok(None) => true,
            });
            // Continue what was cut off: everything found at start, later a worker of this window that was killed.
            let due = resume_at.is_some_and(|at| Instant::now() >= at);
            let killed = resume_at.is_some() && ended.iter().any(|id| chat::interrupted(&store, id));
            if due || killed {
                if due {
                    // From now on only this window's own workers are looked at (in the line above).
                    resume_at = Some(Instant::now() + Duration::from_secs(86_400 * 365));
                }
                let continued = continue_cut_off(&store);
                if !continued.is_empty() {
                    let mut s = state.borrow_mut();
                    for (id, child) in continued {
                        let tab = Tab::Chat(id.clone());
                        if !s.tabs.contains(&tab) {
                            s.tabs.push(tab);
                        }
                        s.workers.insert(id, child);
                    }
                    s.shown = None;
                    drop(s);
                    notice.set_text("Continuing an answer that was cut off.");
                    rebuild_tabs();
                }
            }
            // A message that was not sent goes back into the box, ready to be sent again.
            let active = state.borrow().active.clone();
            for id in &ended {
                let sent = state.borrow_mut().sent_files.remove(id);
                let tab = Tab::Chat(id.clone());
                let history = chat::messages(&store, id);
                if let Some(text) = not_sent(&history)
                    && chat::queued_count(&store, id).is_ok_and(|n| n == 0)
                {
                    let (original, files) = sent.unwrap_or((text, Vec::new()));
                    if active.as_ref() == Some(&tab) {
                        if input.buffer().char_count() == 0 && state.borrow().files().is_empty() {
                            let mut s = state.borrow_mut();
                            s.files.insert(tab, files);
                            s.files_changed = true;
                            input.buffer().set_text(&original);
                        }
                    } else if let Ok((draft, attached)) = chat::attachment::load_draft(&store, Some(id))
                        && draft.is_empty()
                        && attached.is_empty()
                        && let Err(e) = chat::attachment::save_draft(&store, Some(id), &original, &files)
                    {
                        notice.set_text(&format!("Could not restore unsent draft: {e}"));
                    }
                }
            }
            if finished {
                // Not a redraw: the finished answer is already on screen (the view shows turns as they stream).
                state.borrow_mut().recount_videos = true;
                rebuild_tabs();
            }
            if !root.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            let active = state.borrow().active.clone();
            let chat = match &active {
                Some(Tab::Chat(id)) => chat::load(&store, id).ok(),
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
            if let Some(page) = page.upgrade() {
                tools.fit(page.height());
                composer.fit();
            }
            let busy = chat.as_ref().is_some_and(|chat| chat::running(&store, &chat.id).is_some());
            answering.set(busy);
            let undoable = chat.as_ref().map_or(0, |chat| chat::undoable(&store, &chat.id));
            send.set_sensitive(active.is_some());
            send.set_tooltip_text(Some(if busy {
                "Queue: waits until this answer finishes, never interrupts the model"
            } else {
                "Send (Ctrl+Enter)"
            }));
            stop.set_visible(busy);
            undo.set_visible(undoable > 0 && !busy);
            evidence.set_visible(chat.is_some());
            // Counted only when the conversation changes (not on every refresh).
            if state.borrow().shown.is_none() || std::mem::take(&mut state.borrow_mut().recount_videos) {
                videos.set_visible(
                    chat.as_ref().is_some_and(|chat| !asscode_core::evidence::videos(&store, &chat.id).is_empty()),
                );
            }
            let checking = busy
                && chat
                    .as_ref()
                    .and_then(|chat| chat::turns(&store, &chat.id).pop())
                    .is_some_and(|(_, dir)| dir.join(asscode_providers::CHECKING).exists());
            let delivery = chat.as_ref().and_then(|chat| chat::delivery(&store, &chat.id));
            let status = if let Some(status) = delivery {
                status
            } else if checking {
                "Safety check before the first answer… (Stop ends it)"
            } else if busy {
                "Answering… (Stop ends it)"
            } else {
                ""
            };
            let count = chat.as_ref().map_or(Ok(0), |chat| chat::queued_count(&store, &chat.id));
            recover.set_visible(!busy && matches!(count, Ok(1..)));
            let queue = match count {
                Ok(0) => String::new(),
                Ok(n) if busy => format!(" {n} queued or in progress."),
                Ok(n) => format!(" {n} paused. Load queued to review."),
                Err(e) => format!(" Could not read queue: {e}"),
            };
            hint.set_text(format!("Ctrl+Enter sends. {status}{queue}").trim_end());
            working.set_spinning(busy);
            working.set_visible(busy);
            undo.set_tooltip_text(Some(&format!("Undo file changes ({undoable})")));
            changes.set_visible(undoable > 0 || changes.is_active());
            let showing_changes = state.borrow().showing_changes;
            let adjustment = transcript.vadjustment();
            let position = adjustment.value();
            // What is shown: "chat:<id>" (the conversation, updated in place) or the file changes.
            let showing = match (&chat, showing_changes) {
                (Some(chat), true) => format!("changes:{}", chat.id),
                (Some(chat), false) => format!("chat:{}", chat.id),
                (None, _) => String::new(),
            };
            let fresh = state.borrow().shown.as_ref() != Some(&showing);
            if fresh {
                reading = Reading::default();
            }
            let news = match &chat {
                Some(chat) => reading.read(&store, chat),
                None => fresh.then(Vec::new),
            };
            let talked = news.is_some();
            if let Some(blocks) = news {
                let (talk, calls) = tool_tree::split(blocks);
                tools.show(chat.as_ref().map_or("", |chat| &chat.id), &calls, busy);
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
            let changed = match (&chat, showing_changes) {
                (Some(chat), true) => {
                    let copies: Vec<_> = chat::turns(&store, &chat.id)
                        .iter()
                        .map(|(_, dir)| asscode_mcp::changes::stamp(&dir.join("undo")))
                        .collect();
                    if fresh || copies != diffed {
                        diffed = copies;
                        let diffs = chat::diffs(&store, &chat.id);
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
                        show_blocks(&view, &talk[first..], &state);
                        true
                    } else {
                        talked && update_blocks(&view, &talk[first..], &state)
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
            let done = chat.as_ref().is_some_and(|c| {
                let answered = !busy && replying.as_ref() == Some(&c.id);
                let ended = !busy && ended.contains(&c.id) && settled.take().as_ref() != Some(&c.id);
                if answered && !ended {
                    settled = Some(c.id.clone());
                }
                answered || ended
            });
            replying = chat.as_ref().filter(|_| busy).map(|c| c.id.clone());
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
            glib::ControlFlow::Continue
        });
    }

    let open: Rc<dyn Fn(String)> = {
        let state = Rc::clone(&state);
        let rebuild_tabs = Rc::clone(&rebuild_tabs);
        Rc::new(move |id: String| {
            {
                let mut state = state.borrow_mut();
                let tab = Tab::Chat(id);
                if !state.tabs.contains(&tab) {
                    state.tabs.push(tab.clone());
                }
                state.active = Some(tab);
                state.shown = None;
            }
            rebuild_tabs();
        })
    };
    let action = gio::SimpleAction::new("review", Some(glib::VariantTy::STRING));
    if let Some(app) = parent.application() {
        app.add_action(&action);
    }
    let (show, shared, feedback, window) = (open.clone(), store.clone(), notice.clone(), parent.downgrade());
    let page = root.downgrade();
    action.connect_activate(move |_, value| {
        let Some(parent) = window.upgrade() else { return };
        let Some(reference) = value.and_then(|v| v.str()) else { return };
        match chat::review::resolve(&shared, reference) {
            Ok((report, chat)) => {
                if let Some(page) = page.upgrade()
                    && let Some(stack) = page.ancestor(gtk::Stack::static_type()).and_downcast::<gtk::Stack>()
                {
                    stack.set_visible_child_name("chat");
                }
                show(report.id.clone());
                reviewer::choose(&parent, &shared, &state, &feedback, report, chat);
            }
            Err(e) => feedback.set_text(&format!("Cannot open review: {e:#}")),
        }
    });
    review.connect_clicked(move |_| {
        let Some(id) = active_chat() else {
            notice.set_text("Choose a completed chat first");
            return;
        };
        match asscode_core::evidence::chat_page(&store, &id).and_then(|_| chat::review::current(&store, &id)) {
            Ok(r) => action.activate(Some(&r.to_variant())),
            Err(e) => notice.set_text(&format!("No completed report: {e:#}")),
        }
    });
    ChatPage { root, open, refresh_providers, follow, composer }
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

/// How long after the window opens cut-off answers are continued (the session's services are up by then).
const CONTINUE_AFTER: Duration = Duration::from_secs(8);

/// Start a continuation turn for every chat whose answer was cut off (see `chat::continue_interrupted`).
fn continue_cut_off(store: &Path) -> Vec<(String, Child)> {
    let mut started = Vec::new();
    for id in chat::interrupted_chats(store) {
        match chat::continue_interrupted(store, &id) {
            Ok(Some(turn)) => match spawn_worker(store, &id, turn) {
                Ok(child) => started.push((id, child)),
                Err(error) => {
                    let _ = chat::note(store, &id, &format!("Could not start the turn: {error:#}"));
                }
            },
            Ok(None) => {}
            Err(error) => {
                let _ = chat::note(store, &id, &format!("Could not continue the cut-off answer: {error:#}"));
            }
        }
    }
    started
}

fn spawn_worker(store: &Path, id: &str, turn: u32) -> anyhow::Result<Child> {
    // Tests run from the test harness, so they name the desktop binary that serves turns.
    let exe = std::env::var_os("ASSCODE_CHAT_WORKER")
        .map(PathBuf::from)
        .map_or_else(asscode_sandbox::spawn::this_program, Ok);
    exe.map_err(anyhow::Error::from).and_then(|exe| {
        Command::new(exe)
            .arg("--chat-turn")
            .arg(store)
            .arg(id)
            .arg(turn.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Its own process group, so Stop ends the turn and everything it started, nothing else.
            .process_group(0)
            .spawn()
            .map_err(anyhow::Error::from)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asscode_context::read::{LoadedFile, Report};

    #[test]
    fn a_long_conversation_is_laid_out_from_a_message_near_its_end() {
        assert_eq!(window_start(&[]), 0);
        let mut talk = Vec::new();
        for n in 0..100 {
            talk.push(Block::Name(format!("You {n}")));
            talk.push(Block::Text("x".repeat(4000)));
        }
        assert_eq!(window_start(&talk[..4]), 0, "a short chat is shown whole");
        let first = window_start(&talk);
        assert!((170..190).contains(&first) && matches!(talk[first], Block::Name(_)), "{first}");
        let earlier = window_start(&talk[..first]);
        assert!(earlier < first && matches!(talk[earlier], Block::Name(_)));
        // One endless answer is not laid out whole either.
        let mut long = vec![Block::Name("Claude".into())];
        long.extend((0..500).map(|_| Block::Text("y".repeat(1000))));
        assert!(window_start(&long) > 400);
    }

    #[test]
    fn a_message_too_long_to_lay_out_whole_keeps_its_name() {
        let talk = [
            Block::Name("You".into()),
            Block::Literal("x".repeat(ROOM * 3)),
            Block::Name("Claude".into()),
            Block::Text("answer".into()),
        ];
        assert_eq!(window_start(&talk), 0);
    }

    #[test]
    fn a_conversation_is_read_again_only_when_something_was_written() {
        let store = tempfile::tempdir().unwrap();
        let made = chat::create(store.path(), Provider::Claude, None, None).unwrap();
        let dir = store.path().join("chats").join(&made.id);
        std::fs::create_dir_all(dir.join("turns/1")).unwrap();
        std::fs::write(dir.join("turns/1/stream.txt"), "One.").unwrap();
        let said = |text: &str, turn| {
            serde_json::to_string(&chat::Message { role: "model".into(), text: text.into(), time: 0, turn }).unwrap()
                + "\n"
        };
        std::fs::write(dir.join("messages.jsonl"), said("One.", Some(1))).unwrap();
        let mut reading = Reading::default();
        let has = |blocks: Option<Vec<Block>>, text: &str| blocks.unwrap().contains(&Block::Text(text.into()));
        assert!(has(reading.read(store.path(), &made), "One."));
        assert!(reading.read(store.path(), &made).is_none(), "nothing new");
        std::fs::write(dir.join("turns/1/stream.txt"), "One, corrected.").unwrap();
        assert!(has(reading.read(store.path(), &made), "One, corrected."));
        std::fs::write(dir.join("messages.jsonl"), said("One.", Some(1)) + &said("Two.", None)).unwrap();
        assert!(has(reading.read(store.path(), &made), "Two."));
        assert!(reading.read(store.path(), &made).is_none());
    }

    #[test]
    fn only_a_refused_message_goes_back_into_the_box() {
        let message =
            |role: &str, text: &str| chat::Message { role: role.into(), text: text.into(), time: 0, turn: None };
        let you = message("you", "Hello");
        assert_eq!(not_sent(&[you.clone(), message("error", "Not sent: no network")]).as_deref(), Some("Hello"));
        for other in [message("model", "Hi"), message("error", "Stopped by you.")] {
            assert!(not_sent(&[you.clone(), other]).is_none());
        }
        assert!(not_sent(std::slice::from_ref(&you)).is_none());
    }

    #[test]
    fn overlapping_calls_keep_their_own_desktop_and_sandbox_results() {
        let store = tempfile::tempdir().unwrap();
        let dir = store.path().join("chats/c/turns/1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("stream.txt"),
            r#"[tool: bash {"command":"make","desktop":true,"background":true}]
[tool: bash {"command":"make"}]"#,
        )
        .unwrap();
        std::fs::write(dir.join("tools.jsonl"), r#"{"tool":"bash","args":{"command":"make"},"verdict":"failed","detail":"exit status 7"}
{"tool":"bash","args":{"command":"make","desktop":true,"job_id":"b1"},"verdict":"ok","detail":"started background job b1"}"#).unwrap();
        let blocks = turn_blocks(store.path(), "c", 1, false).unwrap();
        let [Block::Tool { title, detail, .. }, Block::Tool { title: other, detail: result, .. }] = blocks.as_slice()
        else {
            panic!("{blocks:?}")
        };
        assert!(title.contains("desktop") && title.ends_with('…') && detail.contains("job b1"));
        assert!(!other.contains("desktop") && other.ends_with('✗') && result.contains("exit status 7"));
    }

    #[test]
    fn a_chat_shows_its_loaded_files_once_and_again_when_they_change() {
        let store = tempfile::tempdir().unwrap();
        let write = |turn: u32, files: &[&str]| {
            let dir = store.path().join(format!("chats/c/turns/{turn}"));
            std::fs::create_dir_all(&dir).unwrap();
            let mut report = Report::default();
            for file in files {
                report.loaded.push(LoadedFile { source: "Codex CLI".into(), path: file.into(), bytes: 9 });
            }
            report.skip("Cursor", Path::new("/x/.cursor"), "the folder is missing");
            std::fs::write(dir.join(asscode_providers::CONTEXT_REPORT), serde_json::to_vec(&report).unwrap()).unwrap();
            std::fs::write(dir.join("stream.txt"), "Hello.").unwrap();
        };
        write(1, &["/x/AGENTS.md"]);
        write(2, &["/x/AGENTS.md"]);
        write(3, &[]);
        let first = turn_blocks(store.path(), "c", 1, false).unwrap();
        let Block::Tool { title, detail, .. } = &first[0] else { panic!("{first:?}") };
        assert_eq!(title, "instructions  1 file(s) loaded, 1 not loaded");
        assert!(detail.contains("1. Codex CLI: /x/AGENTS.md") && detail.contains("the folder is missing"));
        assert_eq!(turn_blocks(store.path(), "c", 2, false).unwrap(), [Block::Text("Hello.".into())]);
        assert_eq!(turn_blocks(store.path(), "c", 3, false).unwrap().len(), 2, "the files changed");
    }
}
