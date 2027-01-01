//! The Handoffs page's own part: a folder for each priority, automatic assignment, and conversation checkpoints.
use super::{Desk, Statuses, choose_file, worker::Request};
use crate::{
    backend::{Action, View},
    widgets::*,
};
use gtk::{gio, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// A provider and model for automatic work; None is `AUTO_PLAN`.
type ModelChoice = Option<(String, String)>;
/// The first choice of model for automatic work.
const AUTO_PLAN: &str = "Automatic: whichever plan has the most left";

struct FolderRow {
    path: gtk::Label,
    choose: gtk::Button,
    clear: gtk::Button,
}

pub(super) struct Handoffs {
    pub(super) root: gtk::Box,
    folder_rows: Vec<FolderRow>,
    auto_switch: gtk::Switch,
    auto_note: gtk::Label,
    /// What the worker last said about the switch, so an older view does not flip it back.
    shown_auto: Rc<Cell<Option<bool>>>,
    sent_auto: Cell<Option<bool>>,
    model_names: gtk::StringList,
    model_pick: gtk::DropDown,
    /// What the list of models offers, in its order.
    auto_choices: Rc<RefCell<Vec<ModelChoice>>>,
    /// Filling the list is not a choice.
    filling_models: Rc<Cell<bool>>,
    capture: gtk::Button,
    checkpoint: gtk::DropDown,
    checkpoint_ids: gtk::StringList,
    checkpoint_keys: Rc<RefCell<Vec<String>>>,
    open_checkpoint: gtk::Button,
}

pub(super) fn build() -> Handoffs {
    let sessions = vertical(5);
    // Which folder holds which priority; the list on the left and automatic assignment both follow from it.
    let mut folder_rows = Vec::new();
    for (index, level) in crate::backend::LEVELS.iter().enumerate() {
        let row = horizontal(6);
        let name = label(&format!("{level} priority"), "detail-title");
        name.set_width_chars(15);
        let path = label("", "muted");
        path.set_widget_name(&format!("priority-folder-{index}"));
        path.set_hexpand(true);
        path.set_wrap(false);
        path.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        let choose = gtk::Button::with_label("Choose folder…");
        choose.set_widget_name(&format!("choose-priority-{index}"));
        let clear = gtk::Button::with_label("Clear");
        clear.set_widget_name(&format!("clear-priority-{index}"));
        clear.set_tooltip_text(Some("Stop using this folder here. Its files are not touched."));
        for widget in [name.upcast_ref::<gtk::Widget>(), path.upcast_ref(), choose.upcast_ref(), clear.upcast_ref()] {
            row.append(widget);
        }
        sessions.append(&row);
        folder_rows.push(FolderRow { path, choose, clear });
    }
    let auto_row = horizontal(10);
    let auto_title = label("Automatic self assign", "detail-title");
    let auto_switch = gtk::Switch::new();
    auto_switch.set_widget_name("auto-assign");
    auto_switch.set_valign(gtk::Align::Center);
    auto_title.set_mnemonic_widget(Some(&auto_switch));
    auto_switch.update_property(&[gtk::accessible::Property::Label("Automatic self assign")]);
    auto_row.append(&auto_title);
    auto_row.append(&auto_switch);
    sessions.append(&auto_row);
    let model_row = horizontal(10);
    let model_names = gtk::StringList::new(&[AUTO_PLAN]);
    let model_pick = gtk::DropDown::builder().model(&model_names).hexpand(true).build();
    model_pick.set_widget_name("auto-model");
    model_row.append(&label("Model it may use", "detail-title"));
    model_row.append(&model_pick);
    sessions.append(&model_row);
    let auto_about = label(
        "Switched on, AssCode starts on the briefs in these folders right away, one at a time: high priority first, then \
         normal, then low. Every .md file in them counts. Jobs show up in Work queue, and finished work waits for you in \
         Review. It works while this window is open.",
        "muted",
    );
    auto_about.set_wrap(true);
    sessions.append(&auto_about);
    let auto_note = label("", "muted");
    auto_note.set_widget_name("auto-status");
    auto_note.set_wrap(true);
    sessions.append(&auto_note);
    let capture_row = horizontal(5);
    let capture = gtk::Button::with_label("Save conversation export…");
    capture.set_widget_name("capture-session");
    capture_row.append(&capture);
    sessions.append(&capture_row);
    let session_row = horizontal(5);
    let checkpoint_ids = gtk::StringList::new(&[]);
    let checkpoint = gtk::DropDown::builder().model(&checkpoint_ids).hexpand(true).build();
    checkpoint.set_widget_name("checkpoint");
    let open_checkpoint = gtk::Button::with_label("Open checkpoint");
    open_checkpoint.set_widget_name("open-checkpoint");
    session_row.append(&checkpoint);
    session_row.append(&open_checkpoint);
    sessions.append(&session_row);
    Handoffs {
        root: sessions,
        folder_rows,
        auto_switch,
        auto_note,
        shown_auto: Rc::default(),
        sent_auto: Cell::new(None),
        model_names,
        model_pick,
        auto_choices: Rc::new(RefCell::new(vec![None])),
        filling_models: Rc::default(),
        capture,
        checkpoint,
        checkpoint_ids,
        checkpoint_keys: Rc::default(),
        open_checkpoint,
    }
}

impl Handoffs {
    pub(super) fn connect(&self, desk: &Desk) {
        let Handoffs { folder_rows, auto_switch, shown_auto, model_pick, auto_choices, filling_models, .. } = self;
        let Handoffs { capture, checkpoint, checkpoint_keys, open_checkpoint, .. } = self;
        let Desk { win, controls, send, .. } = desk;
        let dispatch = desk.dispatch();
        // Straight to the worker: while another action is loading, `dispatch` drops clicks, and a switch must never be
        // ignored.
        {
            let send = send.clone();
            let shown_auto = Rc::clone(shown_auto);
            auto_switch.connect_active_notify(move |switch| {
                if shown_auto.replace(Some(switch.is_active())) != Some(switch.is_active()) {
                    let _ = send.send(Request::Act(Action::AutoAssign(switch.is_active())));
                }
            });
        }
        {
            let send = send.clone();
            let (choices, filling) = (Rc::clone(auto_choices), Rc::clone(filling_models));
            model_pick.connect_selected_notify(move |pick| {
                if !filling.get()
                    && let Some(choice) = choices.borrow().get(pick.selected() as usize)
                {
                    let _ = send.send(Request::Act(Action::AutoModel(choice.clone())));
                }
            });
        }
        for (level, FolderRow { choose, clear, .. }) in folder_rows.iter().enumerate() {
            let parent = win.clone();
            let assign = send.clone();
            choose.connect_clicked(move |_| {
                let name = crate::backend::LEVELS[level].to_lowercase();
                let dialog =
                    gtk::FileDialog::builder().title(format!("Folder for {name} priority briefs")).modal(true).build();
                let assign = assign.clone();
                dialog.select_folder(Some(&parent), gio::Cancellable::NONE, move |result| {
                    if let Some(path) = result.ok().and_then(|folder| folder.path()) {
                        let folder = Some(path.to_string_lossy().into_owned());
                        let _ = assign.send(Request::Act(Action::PriorityFolder { level, folder }));
                    }
                });
            });
            let send = send.clone();
            clear.connect_clicked(move |_| {
                let _ = send.send(Request::Act(Action::PriorityFolder { level, folder: None }));
            });
        }
        let send_action = dispatch.clone();
        let chosen = Rc::clone(checkpoint_keys);
        let picker = checkpoint.clone();
        open_checkpoint.connect_clicked(move |_| {
            if let Some(id) = chosen.borrow().get(picker.selected() as usize) {
                send_action(Action::Session(id.clone()));
            }
        });
        let send_action = dispatch.clone();
        let state = Rc::clone(controls);
        let parent = win.clone();
        capture.connect_clicked(move |_| {
            let key = state.borrow().view.handoff_key.clone();
            let send_action = send_action.clone();
            choose_file(&parent, "OpenCode conversation export", &["*.json"], move |path| {
                send_action(Action::Capture { key: key.clone(), path })
            });
        });
    }

    /// What the list offers: the plan with the most left, then every model. The owner's choice stays in the list while
    /// its provider is away.
    fn fill_models(&self, providers: &Statuses, chosen: &ModelChoice) {
        let Handoffs { model_names, model_pick, auto_choices, filling_models, .. } = self;
        let mut choices = vec![None];
        let mut names = vec![AUTO_PLAN.to_owned()];
        for status in providers.borrow().iter() {
            for model in &status.models {
                choices.push(Some((status.provider.clone(), model.clone())));
                names.push(format!("{} · {model}", status.label));
            }
        }
        if let Some((provider, model)) = chosen
            && !choices.contains(chosen)
        {
            choices.push(chosen.clone());
            names.push(format!("{provider} · {model} (not available now)"));
        }
        let at = choices.iter().position(|choice| choice == chosen).unwrap_or(0) as u32;
        filling_models.set(true);
        if *auto_choices.borrow() != choices {
            *auto_choices.borrow_mut() = choices;
            model_names.splice(0, model_names.n_items(), &names.iter().map(String::as_str).collect::<Vec<_>>());
        }
        if model_pick.selected() != at {
            model_pick.set_selected(at);
        }
        filling_models.set(false);
    }

    /// `own` is whether the Handoffs page itself is open.
    pub(super) fn show(&self, providers: &Statuses, view: &View, own: bool) {
        let Handoffs { checkpoint_keys, checkpoint_ids, open_checkpoint, capture, folder_rows, .. } = self;
        let Handoffs { auto_switch, auto_note, shown_auto, sent_auto, .. } = self;
        if *checkpoint_keys.borrow() != view.checkpoints.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            *checkpoint_keys.borrow_mut() = view.checkpoints.iter().map(|(id, _)| id.clone()).collect();
            let labels: Vec<&str> = view.checkpoints.iter().map(|(_, label)| label.as_str()).collect();
            checkpoint_ids.splice(0, checkpoint_ids.n_items(), &labels);
        }
        open_checkpoint.set_sensitive(!view.checkpoints.is_empty());
        if own {
            // Changed by the worker (or shown for the first time), not a click on its way there.
            if sent_auto.replace(Some(view.auto_on)) != Some(view.auto_on) && shown_auto.get() != Some(view.auto_on) {
                shown_auto.set(Some(view.auto_on));
                auto_switch.set_active(view.auto_on);
            }
            auto_note.set_text(&view.auto_status);
            self.fill_models(providers, &view.auto_model);
            for (FolderRow { path, clear, .. }, folder) in folder_rows.iter().zip(&view.priority_folders) {
                path.set_text(if folder.is_empty() { "No folder chosen" } else { folder });
                path.set_tooltip_text((!folder.is_empty()).then_some(folder.as_str()));
                clear.set_visible(!folder.is_empty());
            }
        }
        capture.set_sensitive(!view.handoff_key.is_empty());
    }
}
