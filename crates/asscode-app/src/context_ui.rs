//! Settings: shared context from other apps. One row per source: a switch, what its folder holds right now, and the
//! folder to change; the owner's own sources can be added and removed. Nothing in a shared folder is ever changed.
use asscode_context::{Globs, Source, read::Overview};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

type Refill = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.add_css_class(class);
    label
}

/// One line on what a source's folder holds.
fn summary(view: &Overview) -> String {
    if !view.found {
        return format!("{} does not exist, so there is nothing to share.", view.folder.display());
    }
    let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = vec![
        count(view.instructions.len(), "instruction file", "instruction files"),
        count(view.memory, "memory or agent file", "memory or agent files"),
        count(view.history, "history file", "history files"),
    ];
    if view.mcp_servers > 0 {
        parts.push(count(view.mcp_servers, "MCP server name", "MCP server names"));
    }
    let mut text = format!("{}: {}.", view.folder.display(), parts.join(", "));
    if !view.notes.is_empty() {
        let shown: Vec<&str> = view.notes.iter().take(3).map(String::as_str).collect();
        text.push_str(&format!(" Not read: {}", shown.join("; ")));
        if view.notes.len() > 3 {
            text.push_str(&format!("; and {} more", view.notes.len() - 3));
        }
        text.push('.');
    }
    text
}

fn split(text: &str) -> Vec<String> {
    text.split(',').map(|glob| glob.trim().to_owned()).filter(|glob| !glob.is_empty()).collect()
}

pub fn build(window: gtk::Window, notice: gtk::Label, store: PathBuf) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.append(&label("Shared context from other apps", "detail-title"));
    root.append(&label(
        "New sessions can use what your other agent apps already keep. Their instructions load at the start, after \
         AssCode's own and the project's; their memory, agents and past sessions are only looked up when needed. \
         AssCode reads the files where they are, never changes them, and never reads sign-in files. What a session uses \
         is sent to its model like the rest of the session. Works in chats and jobs that have a folder.",
        "muted",
    ));
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 6);
    rows.set_widget_name("context-sources");
    root.append(&rows);

    let refill: Refill = Rc::default();
    let report = {
        let refill = Rc::clone(&refill);
        Rc::new(move |result: anyhow::Result<()>, done: &str| {
            match result {
                Ok(()) => notice.set_text(done),
                Err(error) => notice.set_text(&format!("{error:#}")),
            }
            if let Some(refill) = refill.borrow().as_ref() {
                refill();
            }
        })
    };
    let fill: Rc<dyn Fn()> = {
        let (rows, store, window, report) = (rows.clone(), store.clone(), window.clone(), Rc::clone(&report));
        // Only the newest fill writes into the rows' descriptions.
        let latest = Rc::new(Cell::new(0u64));
        Rc::new(move || {
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            latest.set(latest.get() + 1);
            let sources = asscode_context::sources(&store);
            let mut states = Vec::new();
            for source in &sources {
                let state = row(&rows, source, &store, &window, &report);
                states.push(state);
            }
            let (latest, mine) = (Rc::clone(&latest), latest.get());
            // Looking through the folders can take a moment; the window stays responsive.
            glib::spawn_future_local(async move {
                let look = move || sources.iter().map(asscode_context::read::overview).collect::<Vec<_>>();
                let Ok(views) = gio::spawn_blocking(look).await else { return };
                if latest.get() == mine {
                    for (state, view) in states.iter().zip(&views) {
                        state.set_text(&summary(view));
                    }
                }
            });
        })
    };
    *refill.borrow_mut() = Some(Rc::clone(&fill));
    root.connect_map(move |_| fill());

    let add = gtk::Button::with_label("Add another folder…");
    add.set_widget_name("context-add");
    add.set_halign(gtk::Align::Start);
    root.append(&add);
    add.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title("Choose a folder to share with AssCode").modal(true).build();
        let (store, report, parent) = (store.clone(), Rc::clone(&report), window.clone());
        dialog.select_folder(Some(&window), gio::Cancellable::NONE, move |result| {
            if let Some(path) = result.ok().and_then(|folder| folder.path()) {
                describe(&parent, path, store, report);
            }
        });
    });
    root
}

type Report = Rc<dyn Fn(anyhow::Result<()>, &str)>;

fn row(
    rows: &gtk::Box,
    source: &Source,
    store: &std::path::Path,
    window: &gtk::Window,
    report: &Rc<impl Fn(anyhow::Result<()>, &str) + 'static>,
) -> gtk::Label {
    let line = crate::fit::row(10);
    let switch = gtk::CheckButton::with_label(&source.name);
    switch.set_widget_name(&format!("context-{}", source.id));
    switch.set_active(source.enabled);
    switch.set_hexpand(true);
    line.append(&switch);
    {
        let (source, store, report) = (source.clone(), store.to_path_buf(), Rc::clone(report));
        switch.connect_toggled(move |switch| {
            let changed = Source { enabled: switch.is_active(), ..source.clone() };
            let done = if changed.enabled {
                format!("{} is shared with new sessions.", source.name)
            } else {
                format!("{} is no longer shared; new sessions get nothing from it.", source.name)
            };
            report(asscode_context::save(&store, &changed), &done);
        });
    }
    let choose = gtk::Button::with_label("Change folder…");
    choose.set_tooltip_text(Some("If this app keeps its files somewhere else"));
    line.append(&choose);
    {
        let (source, store, report, window) = (source.clone(), store.to_path_buf(), Rc::clone(report), window.clone());
        choose.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder().title(format!("{}'s folder", source.name)).modal(true).build();
            let (source, store, report) = (source.clone(), store.clone(), Rc::clone(&report));
            dialog.select_folder(Some(&window), gio::Cancellable::NONE, move |result| {
                if let Some(folder) = result.ok().and_then(|folder| folder.path()) {
                    let done = format!("{} is read from {} now.", source.name, folder.display());
                    report(asscode_context::save(&store, &Source { folder, ..source.clone() }), &done);
                }
            });
        });
    }
    if source.custom.is_some() {
        let remove = gtk::Button::with_label("Remove");
        remove.set_widget_name(&format!("context-remove-{}", source.id));
        line.append(&remove);
        let (source, store, report) = (source.clone(), store.to_path_buf(), Rc::clone(report));
        remove.connect_clicked(move |_| {
            let done = format!("{} is no longer a source (nothing in it was touched).", source.name);
            report(asscode_context::remove(&store, &source.id), &done);
        });
    }
    rows.append(&line);
    let state = label("Looking…", "muted");
    state.set_widget_name(&format!("context-state-{}", source.id));
    state.set_margin_start(28);
    rows.append(&state);
    state
}

/// For a folder of the owner's own: which files are what.
fn describe(parent: &gtk::Window, folder: PathBuf, store: PathBuf, report: Report) {
    let dialog = gtk::Window::builder()
        .title("What is in this folder?")
        .transient_for(parent)
        .modal(true)
        .default_width(520)
        .build();
    dialog.set_widget_name("context-dialog");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    for set in
        [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end]
    {
        set(&content, 16);
    }
    content.append(&label(&folder.display().to_string(), "detail-title"));
    content.append(&label(
        "Name the files by pattern, separated by commas, for example *.md or notes/**/*.md. Files no pattern names are \
         never read. Sign-in files, keys and .env files are never read, whatever the pattern.",
        "muted",
    ));
    let entry = |title: &str, name: &str, value: &str| {
        content.append(&label(title, "muted"));
        let entry = gtk::Entry::builder().text(value).build();
        entry.set_widget_name(name);
        content.append(&entry);
        entry
    };
    let instructions = entry("Instructions (loaded into every new session)", "context-globs-instructions", "");
    let memory = entry("Memory and agents (looked up when needed)", "context-globs-memory", "**/*.md");
    let history = entry("History (searched only)", "context-globs-history", "");
    let problem = label("", "muted");
    problem.set_widget_name("context-problem");
    content.append(&problem);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let share = gtk::Button::with_label("Share folder");
    share.set_widget_name("context-share");
    share.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&share);
    content.append(&buttons);
    dialog.set_child(Some(&content));
    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| dialog.close());
    }
    {
        let dialog = dialog.clone();
        share.connect_clicked(move |_| {
            let globs = Globs {
                instructions: split(&instructions.text()),
                memory: split(&memory.text()),
                history: split(&history.text()),
            };
            match asscode_context::save(&store, &asscode_context::custom(&store, &folder, globs)) {
                Ok(()) => {
                    report(Ok(()), &format!("{} is shared with new sessions.", folder.display()));
                    dialog.close();
                }
                // The patterns stay as typed, to be corrected.
                Err(error) => problem.set_text(&format!("{error:#}")),
            }
        });
    }
    dialog.present();
}

#[cfg(test)]
pub fn describe_for_test(parent: &gtk::Window, folder: PathBuf, store: PathBuf) {
    describe(parent, folder, store, Rc::new(|_, _| {}));
}
