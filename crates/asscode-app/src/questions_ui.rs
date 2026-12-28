//! "A model needs your decision": shows what a model asked with `ask_owner`, one call at a time: a question, or all
//! the questions it asked together, each with its options, room for the owner's own answer, and Skip. The model's tool
//! call is waiting for the answers.
use asscode_store::questions::{self, Answer, Question};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(70);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

/// Which job or chat asked, from the run folder the question came from.
fn origin_name(store: &Path, origin: &Path) -> String {
    let parts: Vec<String> = origin.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    if let Some(index) = parts.iter().position(|part| part == "chats")
        && let Some(id) = parts.get(index + 1)
        && let Ok(chat) = asscode_core::chat::load(store, id)
    {
        return format!("Chat “{}”", chat.title);
    }
    if let Ok(key) = std::fs::read_to_string(origin.join("task"))
        && let Ok(tasks) = asscode_core::queue::Queue::open(store, false).and_then(|queue| queue.list(true))
        && let Some(task) = tasks.iter().find(|task| task.key == key)
    {
        return format!("Job “{}”", task.title);
    }
    "A model".into()
}

/// One question's part of the window.
#[derive(Clone)]
struct Part {
    id: String,
    root: gtk::Box,
    options: Vec<(gtk::CheckButton, String)>,
    own: gtk::Entry,
    /// Only among several questions: leave this one to the model.
    skip: Option<gtk::CheckButton>,
}

impl Part {
    fn new(question: &Question, number: Option<(usize, usize)>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        if let Some((number, of)) = number {
            root.append(&label(&format!("{number} of {of}"), "dim-label"));
        }
        let asked = label(&question.question, "heading");
        asked.set_selectable(true);
        root.append(&asked);
        let mut options: Vec<(gtk::CheckButton, String)> = Vec::new();
        for option in &question.options {
            let button = gtk::CheckButton::with_label(&option.label);
            button.set_widget_name("question-option");
            if !question.multiple
                && let Some((first, _)) = options.first()
            {
                button.set_group(Some(first));
            }
            root.append(&button);
            if !option.description.is_empty() {
                let detail = label(&option.description, "");
                detail.set_margin_start(28);
                root.append(&detail);
            }
            options.push((button, option.label.clone()));
        }
        let own = gtk::Entry::builder()
            .placeholder_text("Or type your own answer (optional, also added to a chosen option)")
            .build();
        own.set_widget_name("question-text");
        root.append(&own);
        let skip = number.map(|_| {
            let skip = gtk::CheckButton::with_label("Skip this one");
            skip.set_widget_name("question-skip-one");
            skip.set_tooltip_text(Some("The model decides this one itself and says what it assumed"));
            let (options, own) = (options.clone(), own.clone());
            skip.connect_toggled(move |skip| {
                for (button, _) in &options {
                    button.set_sensitive(!skip.is_active());
                }
                own.set_sensitive(!skip.is_active());
            });
            root.append(&skip);
            skip
        });
        if question.multiple && number.is_some() {
            root.insert_child_after(&label("You can pick several.", "dim-label"), Some(&asked));
        }
        Self { id: question.id.clone(), root, options, own, skip }
    }

    fn answer(&self) -> Answer {
        if self.skip.as_ref().is_some_and(|skip| skip.is_active()) {
            return Answer { skipped: true, ..Default::default() };
        }
        let chosen =
            self.options.iter().filter(|(button, _)| button.is_active()).map(|(_, label)| label.clone()).collect();
        Answer { chosen, text: self.own.text().to_string(), skipped: false }
    }
}

fn unanswered(answer: &Answer) -> bool {
    !answer.skipped && answer.chosen.is_empty() && answer.text.trim().is_empty()
}

fn show(
    store: &Path,
    parent: &gtk::ApplicationWindow,
    asked: &[Question],
    open: Rc<RefCell<Option<(String, gtk::Window)>>>,
    pause: Rc<std::cell::Cell<u32>>,
) {
    let Some(first) = asked.first() else { return };
    let several = asked.len() > 1;
    let window = gtk::Window::builder()
        .title(if several { "A model needs your decisions" } else { "A model needs your decision" })
        .transient_for(parent)
        .modal(false)
        .default_width(560)
        .build();
    window.set_widget_name("question-window");
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    for side in [
        gtk::Widget::set_margin_top,
        gtk::Widget::set_margin_bottom,
        gtk::Widget::set_margin_start,
        gtk::Widget::set_margin_end,
    ] {
        side(body.upcast_ref(), 16);
    }
    // Paint a solid base even when the desktop theme makes transient windows translucent.
    let panel = gtk::Overlay::new();
    let background = gtk::DrawingArea::new();
    background.set_draw_func(|area, cr, _, _| {
        let fg = area.color();
        let light_text = fg.red() * 0.21 + fg.green() * 0.72 + fg.blue() * 0.07 > 0.55;
        let shade = if light_text { 0.14 } else { 0.98 };
        cr.set_source_rgb(shade, shade, shade);
        let _ = cr.paint();
    });
    panel.set_child(Some(&background));
    panel.add_overlay(&body);
    panel.set_measure_overlay(&body, true);
    window.set_child(Some(&panel));
    let who = origin_name(store, &first.origin);
    body.append(&label(
        &if several { format!("{who} asks {} things:", asked.len()) } else { format!("{who} asks:") },
        "",
    ));
    let parts: Rc<Vec<Part>> = Rc::new(
        asked
            .iter()
            .enumerate()
            .map(|(index, question)| Part::new(question, several.then_some((index + 1, asked.len()))))
            .collect(),
    );
    if several {
        // The questions scroll; who asks, the note and the buttons always stay in view.
        let list = gtk::Box::new(gtk::Orientation::Vertical, 14);
        list.set_margin_end(14);
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            list.append(&part.root);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(620)
            .vexpand(true)
            .child(&list)
            .build();
        scroll.set_widget_name("question-scroll");
        body.append(&scroll);
    } else {
        body.append(&parts[0].root);
    }
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(&parts[0].own));
    let note = label(
        match (several, first.multiple) {
            (true, _) => "Answer each one or skip it; they are sent together.",
            (false, true) => "You can pick several.",
            (false, false) => "Pick one, or type your own answer.",
        },
        "",
    );
    note.set_widget_name("question-note");
    body.append(&note);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_halign(gtk::Align::End);
    let skip = gtk::Button::with_label(if several { "Skip all" } else { "Skip" });
    skip.set_widget_name("question-skip");
    skip.set_tooltip_text(Some("The model decides itself and says what it assumed"));
    let send = gtk::Button::with_label(if several { "Send answers" } else { "Answer" });
    send.set_widget_name("question-answer");
    send.add_css_class("suggested-action");
    row.append(&skip);
    row.append(&send);
    body.append(&row);
    let finish = {
        let store = store.to_path_buf();
        let window = window.clone();
        let open = Rc::clone(&open);
        let note = note.clone();
        move |answers: Vec<(String, Answer)>| match questions::answer_all(&store, &answers) {
            Ok(()) => {
                open.borrow_mut().take();
                window.close();
            }
            Err(error) => note.set_text(&format!("{error:#}")),
        }
    };
    {
        let (finish, parts) = (finish.clone(), Rc::clone(&parts));
        skip.connect_clicked(move |_| {
            let skipped = Answer { skipped: true, ..Default::default() };
            finish(parts.iter().map(|part| (part.id.clone(), skipped.clone())).collect());
        });
    }
    send.connect_clicked(move |_| {
        let answers: Vec<(String, Answer)> = parts.iter().map(|part| (part.id.clone(), part.answer())).collect();
        if several && let Some(index) = answers.iter().position(|(_, answer)| unanswered(answer)) {
            note.set_text(&format!("Question {} has no answer yet: pick an option, type one, or skip it.", index + 1));
            // Focus also scrolls it into view.
            parts[index].own.grab_focus();
            return;
        }
        finish(answers);
    });
    {
        // Closing the window without answering leaves the questions waiting; they come back.
        let open = Rc::clone(&open);
        window.connect_close_request(move |_| {
            if open.borrow_mut().take().is_some() {
                pause.set(8);
            }
            glib::Propagation::Proceed
        });
    }
    *open.borrow_mut() = Some((first.window_key().to_owned(), window.clone()));
    window.present();
}

/// Watch for questions while the window lives.
pub fn watch(store: std::path::PathBuf, parent: gtk::ApplicationWindow) {
    let open: Rc<RefCell<Option<(String, gtk::Window)>>> = Rc::default();
    let weak = parent.downgrade();
    let pause = Rc::new(std::cell::Cell::new(0u32));
    glib::timeout_add_local(Duration::from_millis(600), move || {
        let Some(parent) = weak.upgrade() else { return glib::ControlFlow::Break };
        let showing = open.borrow().as_ref().map(|(key, window)| (key.clone(), window.clone()));
        match showing {
            // The model gave up waiting: close its window.
            Some((key, window)) if !questions::pending(&store).iter().any(|asked| asked.window_key() == key) => {
                open.borrow_mut().take();
                window.close();
            }
            Some(_) => {}
            None => {
                // A question closed without an answer comes back after a short pause.
                if pause.get() > 0 {
                    pause.set(pause.get() - 1);
                } else {
                    let asked = questions::next_window(&store);
                    show(&store, &parent, &asked, Rc::clone(&open), Rc::clone(&pause));
                }
            }
        }
        glib::ControlFlow::Continue
    });
}
