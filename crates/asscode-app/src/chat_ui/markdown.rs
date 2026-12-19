//! Native selectable text. Never interpret model output as GTK markup or load remote content.
use gtk::prelude::*;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

pub(super) fn setup(b: &gtk::TextBuffer) {
    b.create_tag(
        Some("heading"),
        &[("pixels-above-lines", &9i32), ("pixels-below-lines", &4i32), ("scale", &1.25f64), ("weight", &700i32)],
    );
    b.create_tag(Some("strong"), &[("weight", &700i32)]);
    b.create_tag(Some("em"), &[("style", &gtk::pango::Style::Italic)]);
    b.create_tag(Some("strike"), &[("strikethrough", &true)]);
    b.create_tag(Some("code"), &[("family", &"monospace"), ("background", &"#233344"), ("foreground", &"#edf6ff")]);
    b.create_tag(
        Some("fence"),
        &[
            ("paragraph-background", &"#233344"),
            ("pixels-above-lines", &2i32),
            ("pixels-below-lines", &2i32),
            ("left-margin", &14i32),
        ],
    );
}

fn spans(input: &str, mut emit: impl FnMut(&str, &[&str])) {
    let mut styles = Vec::new();
    let mut lists = Vec::new();
    let mut destinations = Vec::new();
    let mut newline = true;
    for event in
        Parser::new_ext(input, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS)
    {
        let text = match event {
            Event::Start(tag) => {
                match tag {
                    Tag::Heading { .. } => styles.push("heading"),
                    Tag::Strong => styles.push("strong"),
                    Tag::Emphasis => styles.push("em"),
                    Tag::Strikethrough => styles.push("strike"),
                    Tag::CodeBlock(_) => {
                        styles.extend(["code", "fence"]);
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => destinations.push(dest_url),
                    Tag::List(n) => {
                        if !newline {
                            emit("\n", &styles);
                            newline = true;
                        }
                        lists.push(n);
                    }
                    Tag::Item => {
                        emit(&"  ".repeat(lists.len().saturating_sub(1)), &styles);
                        if let Some(Some(n)) = lists.last_mut() {
                            emit(&format!("{n}. "), &styles);
                            *n = n.saturating_add(1);
                        } else {
                            emit("• ", &styles);
                        }
                        newline = false;
                    }
                    Tag::BlockQuote(_) => emit("│ ", &styles),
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
                        styles.pop();
                        styles.pop();
                    }
                    TagEnd::List(_) => {
                        lists.pop();
                    }
                    TagEnd::Link | TagEnd::Image => {
                        if let Some(url) = destinations.pop() {
                            emit(&format!(" ({url})"), &styles);
                            newline = false;
                        }
                    }
                    TagEnd::TableCell => emit("   ", &styles),
                    _ => {}
                }
                if !newline
                    && matches!(
                        end,
                        TagEnd::Heading(_)
                            | TagEnd::Paragraph
                            | TagEnd::Item
                            | TagEnd::CodeBlock
                            | TagEnd::TableHead
                            | TagEnd::TableRow
                    )
                {
                    emit("\n", &styles);
                    newline = true;
                }
                continue;
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => t,
            Event::Code(t) => {
                styles.push("code");
                emit(&t, &styles);
                styles.pop();
                newline = false;
                continue;
            }
            Event::SoftBreak | Event::HardBreak => "\n".into(),
            Event::Rule => "────────\n".into(),
            Event::TaskListMarker(done) => if done { "☑ " } else { "☐ " }.into(),
            _ => continue,
        };
        emit(&text, &styles);
        newline = text.ends_with('\n');
    }
    if !newline {
        emit("\n", &[]);
    }
}

pub(super) fn insert(b: &gtk::TextBuffer, text: &str) {
    let mut end = b.end_iter();
    spans(text, |s, tags| b.insert_with_tags_by_name(&mut end, s, tags));
}

#[test]
fn code_is_literal_and_links_are_visible() {
    let mut out = String::new();
    spans("# Heading\n**bold** [site](https://example.org)\n\n```sh\n  **x** <b> &\n```", |s, t| {
        if s.contains("**x**") {
            assert!(t.contains(&"fence"));
        }
        out.push_str(s);
    });
    assert_eq!(out, "Heading\nbold site (https://example.org)\n  **x** <b> &\n");
}
