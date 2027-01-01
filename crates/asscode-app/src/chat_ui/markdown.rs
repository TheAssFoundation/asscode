//! Native selectable text. Never interpret model output as GTK markup or load remote content.
//!
//! Fenced code blocks behave like GitHub's: the fence lines are never shown, the code sits in its own box with the
//! language name and a Copy button. Everything else is text with inline styles.
use std::time::Duration;

use gtk::prelude::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Debug, PartialEq)]
pub(super) enum Piece {
    Text(String, Vec<&'static str>),
    Code { lang: String, code: String },
}

pub(super) fn setup(b: &gtk::TextBuffer) {
    b.create_tag(
        Some("heading"),
        &[("pixels-above-lines", &9i32), ("pixels-below-lines", &4i32), ("scale", &1.25f64), ("weight", &700i32)],
    );
    // A line that is only bold: what models mostly write where a heading belongs.
    b.create_tag(
        Some("subheading"),
        &[("pixels-above-lines", &10i32), ("pixels-below-lines", &3i32), ("scale", &1.12f64), ("weight", &700i32)],
    );
    b.create_tag(Some("item"), &[("pixels-above-lines", &3i32)]);
    b.create_tag(Some("strong"), &[("weight", &700i32)]);
    b.create_tag(Some("em"), &[("style", &gtk::pango::Style::Italic)]);
    b.create_tag(Some("strike"), &[("strikethrough", &true)]);
    b.create_tag(Some("code"), &[("family", &"monospace"), ("background", &"#233344"), ("foreground", &"#edf6ff")]);
    style_code_boxes();
}

fn style_code_boxes() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        ".code-block { background-color: #233344; border-radius: 8px; padding: 0 0 6px 0; }
         .code-block .code-bar { padding: 2px 6px 0 10px; }
         .code-block .code-text { color: #edf6ff; }
         button.chat-over { background: #2f4a66; color: #edf6ff; border: 1px solid #6f8fb0; border-radius: 999px;
             padding: 4px 16px; box-shadow: 0 2px 8px rgba(0, 0, 0, 0.45); }
         button.chat-over:hover { background: #3d5f82; }",
    );
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

fn emit(out: &mut Vec<Piece>, text: &str, styles: &[&'static str]) {
    out.push(Piece::Text(text.to_owned(), styles.to_vec()));
}

/// Whether the paragraph whose events follow has a first line that is bold and nothing else.
fn starts_with_bold_line(paragraph: &[Event]) -> bool {
    if paragraph.first() != Some(&Event::Start(Tag::Strong)) {
        return false;
    }
    let Some(end) = paragraph.iter().position(|event| *event == Event::End(TagEnd::Strong)) else { return false };
    let breaks = |event: &Event| matches!(event, Event::SoftBreak | Event::HardBreak);
    !paragraph[..end].iter().any(breaks)
        && paragraph.get(end + 1).is_some_and(|next| breaks(next) || *next == Event::End(TagEnd::Paragraph))
}

pub(super) fn pieces(input: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut styles: Vec<&'static str> = Vec::new();
    let mut lists = Vec::new();
    let mut destinations = Vec::new();
    let mut newline = true;
    // The code block being read: (language, text so far).
    let mut code: Option<(String, String)> = None;
    let events: Vec<Event> =
        Parser::new_ext(input, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS)
            .collect();
    // How many lists and quotes are open, and the bold text that is a subheading.
    let (mut nested, mut subheading) = (0usize, None);
    for (index, event) in events.iter().enumerate() {
        match event {
            Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => nested += 1,
            Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => nested -= 1,
            Event::Start(Tag::Paragraph) if nested == 0 && starts_with_bold_line(&events[index + 1..]) => {
                subheading = Some(index + 1);
            }
            _ => {}
        }
        let event = event.clone();
        if let (Some((_, body)), Event::Text(t)) = (code.as_mut(), &event) {
            body.push_str(t);
            continue;
        }
        let text = match event {
            Event::Start(tag) => {
                match tag {
                    Tag::Heading { .. } => styles.push("heading"),
                    Tag::Strong => styles.push(if subheading == Some(index) { "subheading" } else { "strong" }),
                    Tag::Emphasis => styles.push("em"),
                    Tag::Strikethrough => styles.push("strike"),
                    Tag::CodeBlock(kind) => {
                        let lang = match kind {
                            CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_owned(),
                            CodeBlockKind::Indented => String::new(),
                        };
                        code = Some((lang, String::new()));
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => destinations.push(dest_url),
                    Tag::List(n) => {
                        if !newline {
                            emit(&mut out, "\n", &styles);
                            newline = true;
                        }
                        lists.push(n);
                    }
                    Tag::Item => {
                        styles.push("item");
                        emit(&mut out, &"  ".repeat(lists.len().saturating_sub(1)), &styles);
                        if let Some(Some(n)) = lists.last_mut() {
                            emit(&mut out, &format!("{n}. "), &styles);
                            *n = n.saturating_add(1);
                        } else {
                            emit(&mut out, "• ", &styles);
                        }
                        styles.pop();
                        newline = false;
                    }
                    Tag::BlockQuote(_) => emit(&mut out, "│ ", &styles),
                    Tag::TableHead => styles.push("strong"),
                    _ => {}
                }
                continue;
            }
            Event::End(end) => {
                match end {
                    TagEnd::Heading(_)
                    | TagEnd::Strong
                    | TagEnd::Emphasis
                    | TagEnd::Strikethrough
                    | TagEnd::TableHead => {
                        styles.pop();
                    }
                    TagEnd::CodeBlock => {
                        if let Some((lang, body)) = code.take() {
                            out.push(Piece::Code { lang, code: body.trim_end_matches('\n').to_owned() });
                        }
                        newline = true;
                        continue;
                    }
                    TagEnd::List(_) => {
                        lists.pop();
                    }
                    TagEnd::Link | TagEnd::Image => {
                        if let Some(url) = destinations.pop() {
                            emit(&mut out, &format!(" ({url})"), &styles);
                            newline = false;
                        }
                    }
                    TagEnd::TableCell => emit(&mut out, "   ", &styles),
                    _ => {}
                }
                if !newline
                    && matches!(
                        end,
                        TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item | TagEnd::TableHead | TagEnd::TableRow
                    )
                {
                    emit(&mut out, "\n", &styles);
                    newline = true;
                }
                continue;
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => t.into_string(),
            Event::Code(t) => {
                styles.push("code");
                emit(&mut out, &t, &styles);
                styles.pop();
                newline = false;
                continue;
            }
            Event::SoftBreak | Event::HardBreak => "\n".into(),
            Event::Rule => "────────\n".into(),
            Event::TaskListMarker(done) => if done { "☑ " } else { "☐ " }.into(),
            _ => continue,
        };
        emit(&mut out, &text, &styles);
        newline = text.ends_with('\n');
    }
    if !newline {
        emit(&mut out, "\n", &[]);
    }
    out
}

/// Append `text` at the end of the view's buffer: text as tagged runs, code blocks as boxes with a Copy button.
pub(super) fn insert(view: &gtk::TextView, text: &str) {
    let buffer = view.buffer();
    for piece in pieces(text) {
        match piece {
            Piece::Text(s, tags) => {
                let mut end = buffer.end_iter();
                buffer.insert_with_tags_by_name(&mut end, &s, &tags);
            }
            Piece::Code { lang, code } => {
                let mut end = buffer.end_iter();
                let anchor = buffer.create_child_anchor(&mut end);
                view.add_child_at_anchor(&code_box(view, &lang, &code), &anchor);
                let mut end = buffer.end_iter();
                buffer.insert(&mut end, "\n");
            }
        }
    }
}

fn box_width(view: &gtk::TextView) -> i32 {
    (view.width() - view.left_margin() - view.right_margin() - 28).max(120)
}

/// A text view lays its children out at their natural width, so its code boxes are given the view's width whenever
/// that changes. (Never per frame: one callback that stays makes the window draw all the time.)
pub(super) fn fit_code_boxes(view: &gtk::TextView, transcript: &gtk::ScrolledWindow) {
    let (weak, waiting) = (view.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
    transcript.hadjustment().connect_page_size_notify(move |_| {
        if waiting.replace(true) {
            return;
        }
        let (weak, waiting) = (weak.clone(), std::rc::Rc::clone(&waiting));
        // After the layout that is going on now.
        gtk::glib::idle_add_local_once(move || {
            waiting.set(false);
            let Some(view) = weak.upgrade() else { return };
            let wanted = box_width(&view);
            let mut next = view.first_child();
            while let Some(child) = next {
                if child.has_css_class("code-block") && child.width_request() != wanted {
                    child.set_size_request(wanted, -1);
                }
                next = child.next_sibling();
            }
        });
    });
}

fn code_box(view: &gtk::TextView, lang: &str, code: &str) -> gtk::Box {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("code-block");
    frame.set_margin_top(6);
    frame.set_margin_bottom(6);
    frame.set_margin_start(14);
    frame.set_margin_end(14);
    frame.set_size_request(box_width(view), -1);

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.add_css_class("code-bar");
    let name = gtk::Label::new(Some(if lang.is_empty() { "code" } else { lang }));
    name.add_css_class("dim-label");
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let copy = gtk::Button::with_label("Copy");
    copy.add_css_class("flat");
    copy.set_widget_name("chat-copy-code");
    copy.set_cursor_from_name(Some("pointer"));
    copy.set_tooltip_text(Some("Copy this code block"));
    let text = code.to_owned();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&text);
        button.set_label("Copied");
        let again = button.clone();
        gtk::glib::timeout_add_local_once(Duration::from_millis(1500), move || again.set_label("Copy"));
    });
    bar.append(&name);
    bar.append(&copy);

    let body = gtk::Label::new(Some(code));
    body.add_css_class("code-text");
    body.add_css_class("monospace");
    body.set_xalign(0.0);
    body.set_selectable(true);
    body.set_margin_start(10);
    body.set_margin_end(10);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();

    frame.append(&bar);
    frame.append(&scroll);
    frame
}

#[test]
fn fences_are_code_pieces_without_fence_lines() {
    let pieces =
        pieces("# Heading\n**bold** [site](https://example.org)\n\n```bash\nls -la\n  **x** <b> &\n```\nafter");
    assert!(pieces.contains(&Piece::Code { lang: "bash".into(), code: "ls -la\n  **x** <b> &".into() }), "{pieces:?}");
    let text: String =
        pieces.iter().filter_map(|piece| if let Piece::Text(s, _) = piece { Some(s.as_str()) } else { None }).collect();
    assert!(!text.contains("```"), "fence line leaked: {text:?}");
    assert!(!text.contains("ls -la"), "code leaked into text: {text:?}");
    assert_eq!(text, "Heading\nbold site (https://example.org)\nafter\n");
}

#[test]
fn indented_and_unlabelled_code_still_boxed() {
    let pieces = pieces("    plain\n\n```\nx\n```\n");
    assert_eq!(
        pieces,
        vec![
            Piece::Code { lang: String::new(), code: "plain".into() },
            Piece::Code { lang: String::new(), code: "x".into() },
        ]
    );
}

/// The text of every run that carries `style`.
#[cfg(test)]
fn styled(input: &str, style: &str) -> Vec<String> {
    let run = |piece| match piece {
        Piece::Text(text, styles) if styles.contains(&style) => Some(text),
        _ => None,
    };
    pieces(input).into_iter().filter_map(run).collect()
}

#[test]
fn a_line_that_is_only_bold_is_a_subheading() {
    for input in [
        "**What it shows**",
        "**What it shows**\n- one\n- two",
        "**What it shows**\n\n- one",
        "**What it shows**\nThe text goes on here.",
        "**What it shows**  \nThe text goes on here.",
        "Before.\n\n**What it shows**\n\nAfter.",
    ] {
        assert_eq!(styled(input, "subheading"), ["What it shows"], "{input:?}");
        assert!(styled(input, "strong").is_empty(), "{input:?}");
    }
    assert_eq!(styled("**Run `make` first**\ntext", "subheading").concat(), "Run make first");
}

#[test]
fn bold_inside_other_text_is_no_subheading() {
    for input in [
        "**Live changes:** I switched it over",
        "**One** and **two**",
        "Text first\n**then bold**",
        "- **In a list item**",
        "- **In a list item**\n  with more text",
        "1. one\n\n   **Second paragraph of an item**",
        "| **a** | b |\n|---|---|\n| **c** | d |",
        "> **Quoted**",
        "**A bold paragraph\nof two lines**",
    ] {
        assert!(styled(input, "subheading").is_empty(), "{input:?}");
        assert!(!styled(input, "strong").is_empty(), "{input:?}");
    }
}

#[test]
fn each_list_item_starts_with_the_item_style_and_no_extra_lines() {
    let input = "Before\n\n- one\n- two\n  - nested\n\n1. first\n2. second";
    assert_eq!(styled(input, "item").concat(), "• •   • 1. 2. ");
    let text: String =
        pieces(input).into_iter().filter_map(|p| if let Piece::Text(s, _) = p { Some(s) } else { None }).collect();
    assert_eq!(text, "Before\n• one\n• two\n  • nested\n1. first\n2. second\n");
}
