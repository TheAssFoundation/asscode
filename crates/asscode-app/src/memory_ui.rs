//! The Memory page: the notes models saved with the `remember` tool (and the owner's own), per workspace. Every
//! later chat and job in that workspace gets them; here they can be read, edited, added and deleted.
use asscode_store::memory;
use gtk::{glib, prelude::*};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

pub(crate) fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

pub(crate) fn date(seconds: u64) -> String {
    glib::DateTime::from_unix_local(seconds as i64)
        .ok()
        .and_then(|time| time.format("%b %e, %H:%M").ok())
        .map(|text| text.to_string())
        .unwrap_or_default()
}

/// Set once the note list builder exists, so its own buttons can refill it.
type Refill = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// A click pins or unpins the note and shows the list again.
fn connect_pin(
    button: &gtk::Button,
    store: &Path,
    workspace: &Path,
    id: &str,
    pinned: bool,
    notice: &gtk::Label,
    again: &Refill,
) {
    let (store, workspace, id) = (store.to_path_buf(), workspace.to_path_buf(), id.to_owned());
    let (notice, again) = (notice.clone(), Rc::clone(again));
    button.connect_clicked(move |_| {
        notice.set_text(&match memory::pin(&store, &workspace, &id, pinned) {
            Ok(()) if pinned => "Note pinned.".to_owned(),
            Ok(()) => "Note unpinned.".to_owned(),
            Err(error) => format!("{error:#}"),
        });
        if let Some(fill) = again.borrow().clone() {
            glib::idle_add_local_once(move || fill());
        }
    });
}

pub fn build(store: PathBuf, policy: Rc<dyn Fn() -> Option<PathBuf>>, notice: gtk::Label) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    for set in
        [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end]
    {
        set(&inner, 12);
    }
    inner.set_vexpand(true);
    root.append(&inner);
    inner.append(&label("Memory notes", "detail-title"));
    inner.append(&label(
        "Short facts and decisions models saved with the remember tool, or that you added. Every later chat and job in that \
         workspace gets the pinned notes and the newest others, 32 KiB together. When that is full, the oldest unpinned notes move to the \
         archive at the end of this page, where models still find them by searching. Pin rules and decisions that must stay.",
        "muted",
    ));
    let workspaces = gtk::StringList::new(&[]);
    let pick = gtk::DropDown::builder().model(&workspaces).build();
    pick.set_widget_name("memory-workspace");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.append(&label("Workspace", "muted"));
    pick.set_hexpand(true);
    row.append(&pick);
    inner.append(&row);
    // A plain box: nothing here is chosen by clicking a row, and themes paint a list row under the pointer.
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.set_widget_name("memory-notes");
    let scroll =
        gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    inner.append(&scroll);
    let add_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let new_note = gtk::Entry::builder().placeholder_text("Add a note of your own…").hexpand(true).build();
    new_note.set_widget_name("memory-new");
    let add = gtk::Button::with_label("Add note");
    add.set_widget_name("memory-add");
    add_row.append(&new_note);
    add_row.append(&add);
    inner.append(&add_row);

    // The workspaces shown in the list: every one with notes, plus the open policy's workspace.
    let shown: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let current = {
        let shown = Rc::clone(&shown);
        let pick = pick.clone();
        move || shown.borrow().get(pick.selected() as usize).cloned()
    };
    let fill_notes: Refill = Rc::default();
    let show_notes: Rc<dyn Fn()> = {
        let store = store.clone();
        let list = list.clone();
        let current = current.clone();
        let notice = notice.clone();
        let again = Rc::clone(&fill_notes);
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let Some(workspace) = current() else {
                list.append(&label(
                    "No notes yet. Notes appear here once a model with tools saves one, or when you add one.",
                    "muted",
                ));
                return;
            };
            let notes = memory::load(&store, &workspace).notes;
            if notes.is_empty() {
                list.append(&label("No notes for this workspace yet.", "muted"));
            }
            for note in notes {
                let line = gtk::Box::new(gtk::Orientation::Vertical, 3);
                line.set_margin_top(4);
                line.set_margin_bottom(4);
                let edit = gtk::Entry::builder().text(&note.text).hexpand(true).build();
                edit.set_widget_name("memory-note");
                let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let who = if note.source == "owner" { "you" } else { "a model" };
                let meta = label(&format!("Saved by {who}, {}", date(note.time)), "muted");
                meta.set_hexpand(true);
                let pin = gtk::ToggleButton::with_label(if note.pinned { "Pinned" } else { "Pin" });
                pin.set_widget_name("memory-pin");
                pin.set_active(note.pinned);
                pin.set_tooltip_text(Some("A pinned note never makes room for newer ones"));
                let save = gtk::Button::with_label("Save");
                let delete = gtk::Button::with_label("Delete");
                delete.add_css_class("destructive-action");
                buttons.append(&meta);
                buttons.append(&pin);
                connect_pin(pin.upcast_ref(), &store, &workspace, &note.id, !note.pinned, &notice, &again);
                buttons.append(&save);
                buttons.append(&delete);
                line.append(&edit);
                line.append(&buttons);
                list.append(&line);
                for (button, removing) in [(save, false), (delete, true)] {
                    let (store, workspace, id, edit, notice, again) = (
                        store.clone(),
                        workspace.clone(),
                        note.id.clone(),
                        edit.clone(),
                        notice.clone(),
                        Rc::clone(&again),
                    );
                    button.connect_clicked(move |_| {
                        let result = if removing {
                            memory::remove(&store, &workspace, &id).map(|()| "Note deleted.")
                        } else {
                            memory::update(&store, &workspace, &id, &edit.text()).map(|()| "Note saved.")
                        };
                        notice.set_text(&match result {
                            Ok(text) => text.to_owned(),
                            Err(error) => format!("{error:#}"),
                        });
                        if let Some(fill) = again.borrow().clone() {
                            glib::idle_add_local_once(move || fill());
                        }
                    });
                }
            }
            let old = memory::archived(&store, &workspace);
            if old.is_empty() {
                return;
            }
            let rows = gtk::Box::new(gtk::Orientation::Vertical, 6);
            let archive =
                gtk::Expander::new(Some(&format!("Archive: {} older notes that models find by searching", old.len())));
            archive.set_widget_name("memory-archive");
            archive.set_child(Some(&rows));
            list.append(&archive);
            // Drawn when opened: an archive only grows.
            let (store, notice, again, old) = (store.clone(), notice.clone(), Rc::clone(&again), RefCell::new(old));
            archive.connect_expanded_notify(move |_| {
                for note in old.take() {
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    let text = label(&note.text, "");
                    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                    text.set_selectable(true);
                    text.set_hexpand(true);
                    let back = gtk::Button::with_label("Pin again");
                    back.set_widget_name("memory-restore");
                    back.set_valign(gtk::Align::Start);
                    back.set_tooltip_text(Some("Bring this note back and keep it"));
                    connect_pin(&back, &store, &workspace, &note.id, true, &notice, &again);
                    row.append(&text);
                    row.append(&back);
                    rows.append(&row);
                }
            });
        })
    };
    *fill_notes.borrow_mut() = Some(Rc::clone(&show_notes));
    let refresh_workspaces: Rc<dyn Fn()> = {
        let store = store.clone();
        let shown = Rc::clone(&shown);
        let workspaces = workspaces.clone();
        let pick = pick.clone();
        let show_notes = Rc::clone(&show_notes);
        Rc::new(move || {
            let previous = shown.borrow().get(pick.selected() as usize).cloned();
            let mut paths: Vec<PathBuf> =
                memory::workspaces(&store).into_iter().map(|memory| memory.workspace).collect();
            let open = policy()
                .and_then(|path| asscode_policy::profile::Profile::load(&path).ok())
                .map(|(profile, _)| profile.workspace);
            if let Some(open) = &open
                && !paths.contains(open)
            {
                paths.insert(0, open.clone());
            }
            let names: Vec<String> = paths.iter().map(|path| path.display().to_string()).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            workspaces.splice(0, workspaces.n_items(), &names);
            let selected = previous.or(open).and_then(|want| paths.iter().position(|path| *path == want)).unwrap_or(0);
            *shown.borrow_mut() = paths;
            pick.set_selected(selected as u32);
            show_notes();
        })
    };
    {
        let show_notes = Rc::clone(&show_notes);
        pick.connect_selected_notify(move |_| show_notes());
    }
    {
        let refresh_workspaces = Rc::clone(&refresh_workspaces);
        root.connect_map(move |_| refresh_workspaces());
    }
    {
        let store = store.clone();
        let current = current.clone();
        let entry = new_note.clone();
        let show_notes = Rc::clone(&show_notes);
        let add_note = move || {
            let new_note = &entry;
            let Some(workspace) = current() else {
                notice.set_text("Open or make a policy first, so AssCode knows which workspace the note is for.");
                return;
            };
            match memory::add(&store, Path::new(&workspace), &new_note.text(), "owner") {
                Ok(_) => {
                    new_note.set_text("");
                    notice.set_text("Note added.");
                    show_notes();
                }
                Err(error) => notice.set_text(&format!("{error:#}")),
            }
        };
        let adding = add_note.clone();
        add.connect_clicked(move |_| adding());
        new_note.connect_activate(move |_| add_note());
    }
    root
}
