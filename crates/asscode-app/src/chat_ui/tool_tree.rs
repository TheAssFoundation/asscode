//! Every tool call of the open chat, in one tree at the top of the page: collapsed to a single line, then one group per
//! answer, then the calls, then a call's input and result. The conversation itself only holds what was said.
use super::Block;
use gtk::{pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Call {
    pub key: String,
    pub title: String,
    pub detail: String,
}

/// The calls of one answer, named after the message it answers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    pub key: String,
    pub about: String,
    pub calls: Vec<Call>,
}

fn failed<'a>(calls: impl IntoIterator<Item = &'a Call>) -> usize {
    calls.into_iter().filter(|call| call.title.ends_with('✗')).count()
}

fn counted(calls: usize, failed: usize) -> String {
    let plural = if calls == 1 { "" } else { "s" };
    let failed = if failed == 0 { String::new() } else { format!(", {failed} failed") };
    format!("{calls} tool call{plural}{failed}")
}

impl Group {
    fn title(&self) -> String {
        format!("{} · {}", counted(self.calls.len(), failed(&self.calls)), self.about)
    }
}

/// The line that is always visible: how many calls, how many failed and, during an answer, the latest one.
pub(super) fn summary(groups: &[Group], answering: bool) -> String {
    let calls = groups.iter().map(|group| group.calls.len()).sum();
    let mut text = counted(calls, failed(groups.iter().flat_map(|group| &group.calls)));
    if answering && let Some(call) = groups.last().and_then(|group| group.calls.last()) {
        text.push_str(&format!(" · latest: {}", call.title));
    }
    text
}

fn shortened(text: &str, limit: usize) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
    if line.chars().count() <= limit {
        return line.to_owned();
    }
    format!("{}…", line.chars().take(limit).collect::<String>())
}

/// Take the tool calls out of the conversation, one group per answer, oldest first.
pub(super) fn split(blocks: Vec<Block>) -> (Vec<Block>, Vec<Group>) {
    let mut talk = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut about = String::new();
    for block in blocks {
        match block {
            Block::Tool { key, title, detail } => {
                let answer = key.rsplit_once(':').map_or(key.as_str(), |(answer, _)| answer).to_owned();
                let call = Call { key, title, detail };
                match groups.last_mut().filter(|group| group.key == answer) {
                    Some(group) => group.calls.push(call),
                    None => groups.push(Group { key: answer, about: about.clone(), calls: vec![call] }),
                }
            }
            other => {
                if let Block::Literal(text) = &other
                    && matches!(talk.last(), Some(Block::Name(name)) if name == "You")
                {
                    about = shortened(text, 70);
                }
                talk.push(other);
            }
        }
    }
    (talk, groups)
}

type Open = Rc<RefCell<HashSet<String>>>;

struct Row {
    expander: gtk::Expander,
    body: gtk::Box,
    group: RefCell<Group>,
    /// Drawn the first time the group is opened: a long chat has hundreds of calls.
    calls: RefCell<Vec<(gtk::Expander, gtk::Label)>>,
    open: Open,
}

/// A row whose one-line title is cut with "…" instead of widening the window.
fn expander(title: &str, name: &str) -> gtk::Expander {
    let label = gtk::Label::new(Some(title));
    // The natural width is capped, so a long path or command is cut with "…" rather than widening the window.
    label.set_max_width_chars(56);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label.set_tooltip_text(Some(title));
    let expander = gtk::Expander::builder().label_widget(&label).build();
    expander.set_widget_name(name);
    expander.add_css_class(name);
    expander
}

fn retitle(expander: &gtk::Expander, title: &str) {
    if let Some(label) = expander.label_widget().and_downcast::<gtk::Label>()
        && label.text() != title
    {
        label.set_text(title);
        label.set_tooltip_text(Some(title));
    }
}

impl Row {
    fn new(group: &Group, open: &Open) -> Rc<Self> {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.set_margin_start(18);
        let head = expander(&group.title(), "chat-tool-group");
        head.set_child(Some(&body));
        let row = Rc::new(Self {
            expander: head,
            body,
            group: RefCell::new(group.clone()),
            calls: RefCell::default(),
            open: Rc::clone(open),
        });
        let weak = Rc::downgrade(&row);
        row.expander.connect_expanded_notify(move |head| {
            let Some(row) = weak.upgrade() else { return };
            let key = row.group.borrow().key.clone();
            if head.is_expanded() {
                row.open.borrow_mut().insert(key);
                row.draw();
            } else {
                row.open.borrow_mut().remove(&key);
            }
        });
        let opened = open.borrow().contains(&group.key);
        row.expander.set_expanded(opened);
        row
    }

    fn update(&self, group: &Group) {
        if *self.group.borrow() == *group {
            return;
        }
        self.group.replace(group.clone());
        retitle(&self.expander, &group.title());
        if self.expander.is_expanded() {
            self.draw();
        }
    }

    /// Bring the calls up to date in place, so an opened one stays open while the answer goes on.
    fn draw(&self) {
        let group = self.group.borrow();
        let mut drawn = self.calls.borrow_mut();
        for (index, call) in group.calls.iter().enumerate() {
            if let Some((head, detail)) = drawn.get(index) {
                retitle(head, &call.title);
                if detail.text() != call.detail {
                    detail.set_text(&call.detail);
                }
                continue;
            }
            let detail = gtk::Label::new(Some(&call.detail));
            detail.set_xalign(0.0);
            detail.set_wrap(true);
            detail.set_wrap_mode(pango::WrapMode::WordChar);
            // Wrapped inside a capped width: a long path breaks onto more lines instead of widening the window.
            detail.set_max_width_chars(72);
            detail.set_selectable(true);
            detail.add_css_class("monospace");
            detail.set_margin_start(18);
            let head = expander(&call.title, "chat-tool");
            head.set_child(Some(&detail));
            head.set_expanded(self.open.borrow().contains(&call.key));
            let (open, key) = (Rc::clone(&self.open), call.key.clone());
            head.connect_expanded_notify(move |head| {
                if head.is_expanded() {
                    open.borrow_mut().insert(key.clone());
                } else {
                    open.borrow_mut().remove(&key);
                }
            });
            self.body.append(&head);
            drawn.push((head, detail));
        }
    }
}

#[derive(Clone)]
pub(super) struct ToolTree {
    pub root: gtk::Expander,
    list: gtk::Box,
    scroll: gtk::ScrolledWindow,
    rows: Rc<RefCell<Vec<Rc<Row>>>>,
    chat: Rc<RefCell<String>>,
    open: Open,
    room: Rc<Cell<i32>>,
}

impl ToolTree {
    pub(super) fn new() -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.set_margin_start(18);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .build();
        let root = expander("", "chat-tools-tree");
        root.set_child(Some(&scroll));
        root.set_visible(false);
        root.set_tooltip_text(Some(
            "What the agent ran, by answer, newest answer first. Open a call to see its result.",
        ));
        let rows: Rc<RefCell<Vec<Rc<Row>>>> = Rc::default();
        let shown = Rc::clone(&rows);
        root.connect_expanded_notify(move |root| {
            // Opened with everything closed: go straight to the newest answer's calls.
            let rows = shown.borrow().clone();
            if root.is_expanded()
                && rows.iter().all(|row| !row.expander.is_expanded())
                && let Some(newest) = rows.last()
            {
                newest.expander.set_expanded(true);
            }
        });
        Self { root, list, scroll, rows, chat: Rc::default(), open: Rc::default(), room: Rc::default() }
    }

    /// The open tree takes at most two fifths of the page; the rest scrolls.
    pub(super) fn fit(&self, page_height: i32) {
        if self.room.replace(page_height) != page_height {
            self.scroll.set_max_content_height((page_height * 2 / 5).max(120));
        }
    }

    pub(super) fn show(&self, chat: &str, groups: &[Group], answering: bool) {
        let same = *self.chat.borrow() == chat && {
            let rows = self.rows.borrow();
            rows.len() <= groups.len()
                && rows.iter().zip(groups).all(|(row, group)| row.group.borrow().key == group.key)
        };
        if !same {
            self.chat.replace(chat.to_owned());
            for row in self.rows.take() {
                self.list.remove(&row.expander);
            }
        }
        let drawn = self.rows.borrow().clone();
        for (row, group) in drawn.iter().zip(groups) {
            row.update(group);
        }
        for group in &groups[drawn.len()..] {
            let row = Row::new(group, &self.open);
            self.list.prepend(&row.expander);
            self.rows.borrow_mut().push(row);
        }
        // With the tree open, a new answer (or another chat) shows its calls right away.
        let newest = self.rows.borrow().last().cloned();
        if groups.len() > drawn.len()
            && self.root.is_expanded()
            && let Some(newest) = newest
        {
            newest.expander.set_expanded(true);
        }
        self.root.set_visible(!groups.is_empty());
        retitle(&self.root, &summary(groups, answering));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(key: &str, title: &str) -> Block {
        Block::Tool { key: key.into(), title: title.into(), detail: String::new() }
    }

    #[test]
    fn tool_calls_leave_the_conversation_and_are_grouped_by_answer() {
        let said = |text: &str| Block::Text(text.into());
        let (talk, groups) = split(vec![
            Block::Name("You".into()),
            Block::Literal("\nCheck the build\nplease".into()),
            tool("c:1:context", "instructions"),
            Block::Speaker("Claude".into(), String::new()),
            said("Looking."),
            tool("c:1:0", "bash  make  ✓"),
            said("It builds."),
            tool("c:1:1", "read_file  .env  ✗"),
            Block::Name("You".into()),
            Block::Literal("And the tests".into()),
            Block::Speaker("Claude".into(), String::new()),
            tool("c:2:0", "bash  make test  …"),
        ]);
        assert!(!talk.iter().any(|block| matches!(block, Block::Tool { .. })));
        assert_eq!(talk[3..5], [said("Looking."), said("It builds.")]);
        assert_eq!(groups.iter().map(|group| group.calls.len()).collect::<Vec<_>>(), [3, 1]);
        assert_eq!(groups[0].title(), "3 tool calls, 1 failed · Check the build");
        assert_eq!(groups[1].title(), "1 tool call · And the tests");
        assert_eq!(summary(&groups, false), "4 tool calls, 1 failed");
        assert_eq!(summary(&groups, true), "4 tool calls, 1 failed · latest: bash  make test  …");
    }
}
