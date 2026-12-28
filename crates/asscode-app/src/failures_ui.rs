//! The Failures page: errors that came up in several chat turns or jobs, worst first, as AssCode's tool server counted
//! them (`asscode_store::failures`). The owner can call one fixed or have it ignored.
use crate::memory_ui::{date, label};
use asscode_store::failures::{self, Failure};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

type Refill = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// How many are drawn; the rest is only counted.
const SHOWN: usize = 50;

fn selectable(text: &str, class: &str) -> gtk::Label {
    let line = label(text, class);
    line.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    line.set_selectable(true);
    // The mouse still selects; with the keyboard focus the first one would show up all selected.
    line.set_focusable(false);
    line
}

fn row(each: &Failure) -> (gtk::Box, gtk::Box) {
    let line = gtk::Box::new(gtk::Orientation::Vertical, 3);
    line.set_margin_top(6);
    line.set_margin_bottom(6);
    let error = selectable(&each.error, "");
    error.set_widget_name("failure-error");
    line.append(&error);
    line.append(&label(
        &format!(
            "{} times in {} different answers or jobs  •  {}  •  first {}, last {}",
            each.count,
            each.turns,
            each.tool,
            date(each.first),
            date(each.last)
        ),
        "muted",
    ));
    for (what, command) in [("Failed: ", &each.command), ("Worked afterwards: ", &each.worked)] {
        if !command.is_empty() {
            line.append(&selectable(&format!("{what}{command}"), "muted"));
        }
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&buttons);
    (line, buttons)
}

pub fn build(store: PathBuf, notice: gtk::Label) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    for set in
        [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end]
    {
        set(&root, 12);
    }
    root.append(&label("Failures that keep coming back", "detail-title"));
    root.append(&label(
        "AssCode counts the errors models run into, across all chats and jobs. Whoever hits a known one is told so, with \
         what worked last time. Fixed takes it off the list; it starts again from zero if it comes back. Ignore means \
         nobody is told about it.",
        "muted",
    ));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.set_widget_name("failures");
    root.append(
        &gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build(),
    );
    let again: Refill = Rc::default();
    let fill: Rc<dyn Fn()> = {
        let again = Rc::clone(&again);
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let button = |name: &str, text: &str, id: &str, act: fn(&std::path::Path, &str) -> anyhow::Result<()>| {
                let button = gtk::Button::with_label(text);
                button.set_widget_name(name);
                let (store, id, notice, again) = (store.clone(), id.to_owned(), notice.clone(), Rc::clone(&again));
                button.connect_clicked(move |_| {
                    if let Err(error) = act(&store, &id) {
                        notice.set_text(&format!("{error:#}"));
                    }
                    if let Some(fill) = again.borrow().clone() {
                        glib::idle_add_local_once(move || fill());
                    }
                });
                button
            };
            let all = failures::load(&store);
            let worst = failures::offenders(&all);
            if worst.is_empty() {
                let none = label("Nothing has failed the same way twice yet.", "muted");
                none.set_widget_name("failures-none");
                list.append(&none);
            }
            for each in worst.iter().take(SHOWN) {
                let (line, buttons) = row(each);
                buttons.append(&button("failure-fixed", "Fixed", &each.id, failures::forget));
                buttons.append(&button("failure-ignore", "Ignore", &each.id, |store, id| {
                    failures::ignore(store, id, true)
                }));
                list.append(&line);
                list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            let ignored: Vec<&Failure> = all.iter().filter(|each| each.ignored).collect();
            let once = all.len() - worst.len() - ignored.len();
            let mut rest = Vec::new();
            if worst.len() > SHOWN {
                rest.push(format!("{} more came up several times.", worst.len() - SHOWN));
            }
            if once > 0 {
                rest.push(format!("Seen in only one answer or job so far, not listed: {once}."));
            }
            if !rest.is_empty() {
                let rest = label(&rest.join(" "), "muted");
                rest.set_margin_top(6);
                list.append(&rest);
            }
            if !ignored.is_empty() {
                let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
                for each in &ignored {
                    let (line, buttons) = row(each);
                    buttons.append(&button("failure-watch", "Watch again", &each.id, |store, id| {
                        failures::ignore(store, id, false)
                    }));
                    rows.append(&line);
                }
                let hidden = gtk::Expander::new(Some(&format!("Ignored: {}", ignored.len())));
                hidden.set_child(Some(&rows));
                list.append(&hidden);
            }
        })
    };
    *again.borrow_mut() = Some(Rc::clone(&fill));
    root.connect_map(move |_| fill());
    root
}
