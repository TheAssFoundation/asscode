//! The New job page: a prompt of the owner's or a brief, who should do it, and how.
use super::{Desk, Statuses, worker::Request};
use crate::{
    backend::{Action, View, brief_prompt},
    sign_in::Gate,
    widgets::*,
};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// The buttons over the pages that open this one.
pub(super) struct Openers {
    pub(super) local: gtk::Button,
    pub(super) task_json: gtk::Button,
    pub(super) queue_brief: gtk::Button,
}

pub(super) struct Compose {
    pub(super) title: gtk::Entry,
    make_title: gtk::Label,
    brief_row: gtk::Box,
    open_brief: gtk::Button,
    linked: gtk::Label,
    plan_only: gtk::CheckButton,
    choices: gtk::Box,
    provider_names: gtk::StringList,
    provider_pick: gtk::DropDown,
    model: gtk::DropDown,
    priority: gtk::DropDown,
    use_tools: gtk::CheckButton,
    repository: gtk::Entry,
    reviewer: gtk::DropDown,
    pub(super) input: gtk::TextView,
    pub(super) submit: gtk::Button,
    back: gtk::Button,
    /// Providers that cannot be used now, with the reason.
    missing: Rc<RefCell<Vec<String>>>,
    show_models: Rc<dyn Fn(u32)>,
    label_submit: Rc<dyn Fn()>,
    /// Set while AssCode itself changes the tools box (so only the owner's clicks are remembered).
    remembering_tools: Rc<Cell<bool>>,
    seen_tools: Rc<Cell<Option<bool>>>,
}

pub(super) fn build(desk: &Desk) -> Compose {
    let providers = &desk.providers;
    let composer = vertical(8);
    margins(&composer, 12);
    desk.add_page(&composer, "compose");
    let title = entry("Job title");
    title.set_widget_name("job-title");
    let make_title = label("New job", "detail-title");
    composer.append(&make_title);
    let brief_row = horizontal(7);
    let open_brief = gtk::Button::with_label("Open a handoff…");
    open_brief.set_widget_name("open-brief");
    let linked =
        label("Or start from an existing brief: its text becomes the prompt and the task is linked to it.", "muted");
    linked.set_widget_name("linked-brief");
    linked.set_hexpand(true);
    open_brief.set_valign(gtk::Align::Center);
    brief_row.append(&open_brief);
    brief_row.append(&linked);
    // A queued brief is worked on; ticking this asks only for a plan (off by default).
    let plan_only = gtk::CheckButton::with_label("Plan only");
    plan_only.set_widget_name("plan-only");
    plan_only.set_tooltip_text(Some("Ask the model for a plan instead of doing the brief"));
    plan_only.set_visible(false);
    brief_row.append(&plan_only);
    composer.append(&brief_row);
    composer.append(&title);
    let choices = crate::fit::row(7);
    let provider_names = gtk::StringList::new(&[]);
    let provider_pick = gtk::DropDown::builder().model(&provider_names).build();
    provider_pick.set_widget_name("provider");
    let model_names = gtk::StringList::new(&[]);
    let model = gtk::DropDown::builder().model(&model_names).build();
    model.set_widget_name("model");
    let priority = gtk::DropDown::from_strings(&["High priority", "Normal priority", "Low priority"]);
    priority.set_selected(1);
    // Each choice is labelled; nothing is picked for you: queueing waits until a provider is chosen.
    for (caption, widget) in [
        ("Provider", provider_pick.clone().upcast::<gtk::Widget>()),
        ("Model", model.clone().upcast::<gtk::Widget>()),
        ("Priority", priority.clone().upcast::<gtk::Widget>()),
    ] {
        let field = vertical(2);
        field.append(&label(caption, "muted"));
        field.append(&widget);
        choices.append(&field);
    }
    let crab = crate::crab::beside(&provider_pick, crate::chat_ui::is_claude(providers));
    crab.set_widget_name("job-crab");
    choices.append(&crab);
    composer.append(&choices);
    let provider_note = label("", "muted");
    provider_note.set_widget_name("provider-note");
    composer.append(&provider_note);
    let use_tools = gtk::CheckButton::with_label("Let it use AssCode tools (first add a folder on the Folders page)");
    use_tools.set_widget_name("use-tools");
    use_tools.set_tooltip_text(Some(
        "File tools and ordinary Bash follow your folder rules. Registered commands run in the sandbox and may \
         require approval. Desktop commands and your own MCP servers, if enabled in Settings, act outside the \
         sandbox and Undo.",
    ));
    composer.append(&use_tools);
    let repository = gtk::Entry::new();
    repository.set_placeholder_text(Some("Optional isolation · absolute path to a clean Git repository"));
    composer.append(&repository);
    let reviewer = gtk::DropDown::from_strings(&["Independent review off", "Review with Claude", "Review with OpenAI"]);
    composer.append(&reviewer);
    // Only providers AssCode found working on this computer are offered; the others are named with the reason.
    let missing: Rc<RefCell<Vec<String>>> = Rc::default();
    let show_models: Rc<dyn Fn(u32)> = {
        let providers = Rc::clone(providers);
        let missing = Rc::clone(&missing);
        let model_names = model_names.clone();
        let provider_note = provider_note.clone();
        Rc::new(move |index: u32| {
            let providers = providers.borrow();
            model_names.splice(0, model_names.n_items(), &[]);
            // Item 0 is "Choose a provider…"; providers start at 1.
            let Some(status) = index.checked_sub(1).and_then(|index| providers.get(index as usize)) else {
                let found: Vec<String> = providers.iter().map(|status| status.label.clone()).collect();
                let missing = missing.borrow();
                let mut hint = if found.is_empty() {
                    "AssCode found no provider it can use yet. See the README (What you need) and press Refresh."
                        .to_owned()
                } else {
                    format!("Pick who should do this job. Found on this computer: {}.", found.join(", "))
                };
                if !missing.is_empty() {
                    hint.push_str(&format!(" Not available: {}.", missing.join("; ")));
                }
                provider_note.set_text(&hint);
                return;
            };
            for index in 0..status.models.len() {
                model_names.append(&status.model_label(index));
            }
            provider_note.set_text(&if status.available {
                status.account.clone()
            } else {
                format!("Unavailable: {}", status.note)
            });
        })
    };
    let picked = show_models.clone();
    provider_pick.connect_selected_notify(move |widget| picked(widget.selected()));
    let (edit, input) = editor(false);
    input.set_widget_name("job-input");
    composer.append(&edit);
    let save_row = crate::fit::row(7);
    let submit = gtk::Button::with_label("Queue job");
    submit.set_widget_name("submit-job");
    // Its text names the model: on a narrow tile it is cut off with dots. (GTK 4.12; before that it stays wide.)
    if submit.find_property("can-shrink").is_some() {
        submit.set_property("can-shrink", true);
    }
    submit.add_css_class("suggested-action");
    let back = gtk::Button::with_label("Back");
    save_row.append(&back);
    // The button says exactly what will happen.
    let label_submit: Rc<dyn Fn()> = {
        let submit = submit.clone();
        let provider_pick = provider_pick.clone();
        let model = model.clone();
        let providers = Rc::clone(providers);
        Rc::new(move || {
            let providers = providers.borrow();
            let status = provider_pick.selected().checked_sub(1).and_then(|index| providers.get(index as usize));
            submit.set_label(&match status {
                Some(status) if status.available => {
                    format!("Queue with {} · {}", status.label, status.model_label(model.selected() as usize))
                }
                Some(status) => format!("{} is unavailable", status.label),
                None => "Choose a provider first".into(),
            });
        })
    };
    let relabel = label_submit.clone();
    provider_pick.connect_selected_notify(move |_| relabel());
    let relabel = label_submit.clone();
    model.connect_selected_notify(move |_| relabel());
    save_row.append(&submit);
    composer.append(&save_row);
    Compose {
        title,
        make_title,
        brief_row,
        open_brief,
        linked,
        plan_only,
        choices,
        provider_names,
        provider_pick,
        model,
        priority,
        use_tools,
        repository,
        reviewer,
        input,
        submit,
        back,
        missing,
        show_models,
        label_submit,
        remembering_tools: Rc::default(),
        seen_tools: Rc::default(),
    }
}

impl Compose {
    pub(super) fn connect(&self, desk: &Desk, openers: &Openers, gate: &Gate) {
        self.remember_tools(desk);
        let brief = self.brief(desk, openers);
        self.submit(desk, gate, brief);
    }

    fn remember_tools(&self, desk: &Desk) {
        let Compose { use_tools, remembering_tools, seen_tools, .. } = self;
        let remember_send = desk.send.clone();
        {
            let remembering_tools = Rc::clone(remembering_tools);
            let seen_tools = Rc::clone(seen_tools);
            use_tools.connect_toggled(move |button| {
                if !remembering_tools.get() {
                    seen_tools.set(Some(button.is_active()));
                    let _ = remember_send.send(Request::Act(Action::RememberTools(button.is_active())));
                }
            });
        }
    }

    /// Everything that opens this page or fills it from a brief.
    fn brief(&self, desk: &Desk, openers: &Openers) -> Brief {
        let Compose { title, make_title, brief_row, open_brief, linked, plan_only, choices, input, back, .. } = self;
        let Desk { win, stack, notice, controls, .. } = desk;
        let Openers { local, task_json, queue_brief } = openers;
        let brief_path: Rc<RefCell<Option<String>>> = Rc::default();
        let composing_json = Rc::new(Cell::new(false));
        // Fill the composer from a brief: its name, the instruction (do it, or with "Plan only" just plan it) plus its
        // text, and the link.
        let brief_text: Rc<RefCell<String>> = Rc::default();
        let load_brief = {
            let title = title.clone();
            let input = input.clone();
            let linked = linked.clone();
            let brief_path = Rc::clone(&brief_path);
            let brief_text = Rc::clone(&brief_text);
            let plan_only = plan_only.clone();
            move |path: &str, name: &str, text: &str| {
                title.set_text(name);
                *brief_text.borrow_mut() = text.to_owned();
                plan_only.set_visible(true);
                input.buffer().set_text(&brief_prompt(text, plan_only.is_active()));
                linked.set_text(&format!("Linked brief: {path}"));
                *brief_path.borrow_mut() = Some(path.to_owned());
            }
        };
        {
            let input = input.clone();
            let brief_text = Rc::clone(&brief_text);
            plan_only.connect_toggled(move |check| {
                let text = brief_text.borrow();
                if !text.is_empty() {
                    input.buffer().set_text(&brief_prompt(&text, check.is_active()));
                }
            });
        }
        for (button, json) in [(&local, false), (&task_json, true)] {
            let flags = Rc::clone(&composing_json);
            let stack = stack.clone();
            let choices = choices.clone();
            let title = title.clone();
            let make_title = make_title.clone();
            let input = input.clone();
            let brief_row = brief_row.clone();
            let brief_path = Rc::clone(&brief_path);
            let linked = linked.clone();
            let plan_only = plan_only.clone();
            let brief_text = Rc::clone(&brief_text);
            button.connect_clicked(move |_| {
                *brief_path.borrow_mut() = None;
                brief_text.borrow_mut().clear();
                plan_only.set_visible(false);
                linked.set_text(
                    "Or start from an existing brief: its text becomes the prompt and the task is linked to it.",
                );
                brief_row.set_visible(!json);
                if flags.replace(json) != json {
                    input.buffer().set_text("");
                }
                make_title.set_text(if json { "Paste a task JSON definition" } else { "New job" });
                title.set_visible(!json);
                choices.set_visible(!json);
                stack.set_visible_child_name("compose");
                if json {
                    input.grab_focus();
                } else {
                    title.grab_focus();
                }
            });
        }
        let parent = win.clone();
        let from_file = load_brief.clone();
        let open_notice = notice.clone();
        open_brief.connect_clicked(move |_| {
            let from_file = from_file.clone();
            let open_notice = open_notice.clone();
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Handoff briefs"));
            filter.add_pattern("*.md");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let dialog = gtk::FileDialog::builder().title("Open a handoff brief").modal(true).filters(&filters).build();
            let briefs = glib::user_special_dir(glib::UserDirectory::Documents).map(|docs| docs.join("to-do tasks"));
            if let Some(folder) = briefs.filter(|folder| folder.is_dir()) {
                dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
            }
            dialog.open(Some(&parent), gio::Cancellable::NONE, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                let mut text = String::new();
                use std::io::Read;
                match std::fs::File::open(&path).and_then(|file| file.take(256 * 1024).read_to_string(&mut text)) {
                    Ok(_) => {
                        let name = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Brief").to_owned();
                        from_file(&path.to_string_lossy(), &name, &text);
                    }
                    Err(error) => show_notice(&open_notice, Err(anyhow::anyhow!("cannot read the brief: {error}"))),
                }
            });
        });
        // "Queue this brief" on the Handoffs page: the selected brief goes straight into the composer.
        let state = Rc::clone(controls);
        let from_view = load_brief.clone();
        let compose_stack = stack.clone();
        let compose_flags = Rc::clone(&composing_json);
        let compose_choices = choices.clone();
        let compose_title = title.clone();
        let compose_heading = make_title.clone();
        let compose_row = brief_row.clone();
        queue_brief.connect_clicked(move |_| {
            let view = state.borrow().view.clone();
            let Some(path) = view.selection.strip_prefix("file:") else { return };
            compose_flags.set(false);
            compose_heading.set_text("Queue this brief");
            compose_title.set_visible(true);
            compose_choices.set_visible(true);
            compose_row.set_visible(true);
            from_view(path, &view.brief_name, &view.brief_text);
            compose_stack.set_visible_child_name("compose");
        });
        let back_stack = stack.clone();
        back.connect_clicked(move |_| back_stack.set_visible_child_name("browser"));
        Brief { path: brief_path, json: composing_json }
    }

    fn submit(&self, desk: &Desk, gate: &Gate, brief: Brief) {
        let Compose { title, provider_pick, use_tools, input, submit, .. } = self;
        let (model, priority) = (self.model.clone(), self.priority.clone());
        let (repository, reviewer) = (self.repository.clone(), self.reviewer.clone());
        let Desk { providers, away, notice, .. } = desk;
        let dispatch = desk.dispatch();
        let Brief { path: brief_path, json: composing_json } = brief;
        let submit_input = input.clone();
        let submit_title = title.clone();
        let chosen = Rc::clone(providers);
        let submit_provider = provider_pick.clone();
        let submit_brief = Rc::clone(&brief_path);
        let submit_notice = notice.clone();
        let submit_tools = use_tools.clone();
        let submit_gate = gate.clone();
        let submit_away = Rc::clone(away);
        submit.connect_clicked(move |_| {
            let content = edit_text(&submit_input);
            if !composing_json.get() && submit_provider.selected() == 0 {
                // Nothing is set up yet: start with a sign-in.
                let first = submit_away.borrow().first().and_then(|status| {
                    asscode_providers::Provider::parse(&status.provider).ok().filter(|_| chosen.borrow().is_empty())
                });
                if let Some(provider) = first {
                    submit_gate.check(provider, |_| {});
                    return;
                }
                show_notice(
                    &submit_notice,
                    Err(anyhow::anyhow!("Choose a provider (Claude, OpenAI or Ollama) before queueing.")),
                );
                // The button says "Choose a provider first": clicking it opens the provider list right away.
                if submit_provider.model().is_some_and(|model| model.n_items() > 1) {
                    submit_provider.emit_by_name::<()>("activate", &[]);
                }
                return;
            }
            let (provider, model_name) = chosen
                .borrow()
                .get(submit_provider.selected().saturating_sub(1) as usize)
                .map(|status| {
                    (status.provider.clone(), status.models.get(model.selected() as usize).cloned().unwrap_or_default())
                })
                .unwrap_or_default();
            if composing_json.get() {
                dispatch(Action::TaskJson(content));
            } else {
                let wanted = asscode_providers::Provider::parse(&provider);
                let job = Action::Local {
                    title: submit_title.text().to_string(),
                    prompt: content,
                    provider,
                    model: model_name,
                    repository: (!repository.text().trim().is_empty())
                        .then(|| std::path::PathBuf::from(repository.text().trim())),
                    reviewer: match reviewer.selected() {
                        1 => Some(asscode_providers::Provider::Claude),
                        2 => Some(asscode_providers::Provider::OpenAi),
                        _ => None,
                    },
                    priority: priority.selected().min(2) as i32,
                    brief: submit_brief.borrow().clone(),
                    use_tools: submit_tools.is_active(),
                };
                let (dispatch, reviewer, repository) = (dispatch.clone(), reviewer.clone(), repository.clone());
                let queue = move || {
                    dispatch(job);
                    reviewer.set_selected(0);
                    repository.set_text("");
                };
                match wanted {
                    Ok(provider) => {
                        submit_gate.check(provider, move |_| queue());
                    }
                    Err(_) => queue(),
                }
                return;
            }
            reviewer.set_selected(0);
            repository.set_text("");
        });
    }

    /// The worker looked for providers: offer those that work.
    pub(super) fn offer(&self, providers: &Statuses, away: &Statuses, list: Vec<asscode_providers::Status>) {
        let Compose { provider_names, provider_pick, missing, show_models, label_submit, .. } = self;
        let previous_name = provider_pick
            .selected()
            .checked_sub(1)
            .and_then(|index| providers.borrow().get(index as usize).map(|status| status.label.clone()));
        *missing.borrow_mut() = list
            .iter()
            .filter(|status| !status.available)
            .map(|status| format!("{} ({})", status.label, status.note))
            .collect();
        *away.borrow_mut() = list
            .iter()
            .filter(|status| !status.available && status.provider != asscode_providers::Provider::Ollama.id())
            .cloned()
            .collect();
        *providers.borrow_mut() = list.into_iter().filter(|status| status.available).collect();
        let names: Vec<String> = providers.borrow().iter().map(|status| status.label.clone()).collect();
        let mut items = vec![if names.is_empty() { "No provider found" } else { "Choose a provider…" }];
        items.extend(names.iter().map(String::as_str));
        provider_names.splice(0, provider_names.n_items(), &items);
        // Keep the user's own earlier choice when it is still usable; never pick one for them.
        let keep = previous_name.and_then(|name| names.iter().position(|label| *label == name));
        provider_pick.set_selected(keep.map_or(0, |index| index as u32 + 1));
        show_models(provider_pick.selected());
        label_submit();
    }

    /// The providers in one line.
    pub(super) fn summary(&self, providers: &Statuses) -> String {
        let missing = &self.missing;
        let ready: Vec<String> =
            providers.borrow().iter().filter(|status| status.available).map(|status| status.label.clone()).collect();
        if ready.is_empty() {
            format!("No provider ready. {}", missing.borrow().join(" · "))
        } else {
            format!("Providers: {}", ready.join(", "))
        }
    }

    pub(super) fn show(&self, view: &View) {
        let Compose { use_tools, seen_tools, remembering_tools, .. } = self;
        use_tools.set_sensitive(!view.policy_path.is_empty());
        use_tools.set_label(Some(&if view.policy_path.is_empty() {
            "Let it use AssCode tools (first add a folder on the Folders page)".to_owned()
        } else {
            format!(
                "Let it use AssCode tools in {}",
                if view.workspace.is_empty() { &view.policy_path } else { &view.workspace }
            )
        }));
        // The owner's last choice, as long as a policy is open (applied when it changes, so a view that
        // was on its way while the owner clicked does not flip the box back).
        let wanted = !view.policy_path.is_empty() && view.use_tools;
        if seen_tools.get() != Some(wanted) {
            seen_tools.set(Some(wanted));
            remembering_tools.set(true);
            use_tools.set_active(wanted);
            remembering_tools.set(false);
        }
    }
}

/// What the page was opened for.
struct Brief {
    /// The brief the job is linked to.
    path: Rc<RefCell<Option<String>>>,
    /// A task as JSON instead of a prompt.
    json: Rc<Cell<bool>>,
}
