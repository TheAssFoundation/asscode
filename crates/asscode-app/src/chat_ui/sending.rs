//! Sending a message: each one runs as its own turn process, started and looked after here.
use super::*;

/// The Send button, Ctrl+Enter and "Load the queued messages back".
pub(super) fn connect(
    page: &Page,
    setup: &setup::Setup,
    gate: crate::sign_in::Gate,
    input: &gtk::TextView,
    tray: &attachments::Tray,
    rebuild_tabs: &Rc<dyn Fn()>,
    actions: &actions::Actions,
) {
    let Page { state, store, notice } = page;
    let actions::Actions { send, recover, .. } = actions;
    let deliver = deliver(page, setup, input, rebuild_tabs);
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
    let do_send = when_attached(page, input, tray, checked(page, setup, gate, input, tray, deliver));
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
}

/// Start the turn. `fresh`: a provider that was set up since the list was made.
fn deliver(
    page: &Page,
    setup: &setup::Setup,
    input: &gtk::TextView,
    rebuild_tabs: &Rc<dyn Fn()>,
) -> Rc<dyn Fn(Option<Status>)> {
    let Page { state, store, notice } = page;
    let setup::Setup { providers, provider_pick, model_pick, use_tools, policy, .. } = setup;
    let state = Rc::clone(state);
    let store = store.clone();
    let providers = Rc::clone(providers);
    let provider_pick = provider_pick.clone();
    let model_pick = model_pick.clone();
    let use_tools = use_tools.clone();
    let policy = Rc::clone(policy);
    let input = input.clone();
    let notice = notice.clone();
    let rebuild_tabs = Rc::clone(rebuild_tabs);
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
}

/// Claude and Codex must be installed and signed in before anything is sent; if not, the owner is asked to do that
/// now, and what they wrote stays in the box.
fn checked(
    page: &Page,
    setup: &setup::Setup,
    gate: crate::sign_in::Gate,
    input: &gtk::TextView,
    tray: &attachments::Tray,
    deliver: Rc<dyn Fn(Option<Status>)>,
) -> Rc<dyn Fn()> {
    let Page { state, store, notice } = page;
    let setup::Setup { providers, away, provider_pick, .. } = setup;
    let tray = tray.clone();
    let (state, store, providers, away) = (Rc::clone(state), store.clone(), Rc::clone(providers), Rc::clone(away));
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
}

/// Waits for an attachment that is still being read.
fn when_attached(page: &Page, input: &gtk::TextView, tray: &attachments::Tray, do_send: Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    let Page { state, notice, .. } = page;
    let deferred_tray = tray.clone();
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
}

/// Looks after the turns this window started, and continues answers that were cut off.
pub(super) struct Workers {
    /// Answers cut off by a logout, a restart or a crash are continued once the window has settled.
    resume_at: Option<Instant>,
}

impl Workers {
    pub(super) fn new() -> Self {
        Self { resume_at: std::env::var_os("ASSCODE_NO_CONTINUE").is_none().then(|| Instant::now() + CONTINUE_AFTER) }
    }

    /// Returns the chats whose turn has just ended.
    pub(super) fn look_after(
        &mut self,
        page: &Page,
        input: &gtk::TextView,
        rebuild_tabs: &Rc<dyn Fn()>,
    ) -> Vec<String> {
        let Page { state, store, notice } = page;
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
        let due = self.resume_at.is_some_and(|at| Instant::now() >= at);
        let killed = self.resume_at.is_some() && ended.iter().any(|id| chat::interrupted(store, id));
        if due || killed {
            if due {
                // From now on only this window's own workers are looked at (in the line above).
                self.resume_at = Some(Instant::now() + Duration::from_secs(86_400 * 365));
            }
            let continued = continue_cut_off(store);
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
            let history = chat::messages(store, id);
            if let Some(text) = not_sent(&history)
                && chat::queued_count(store, id).is_ok_and(|n| n == 0)
            {
                let (original, files) = sent.unwrap_or((text, Vec::new()));
                if active.as_ref() == Some(&tab) {
                    if input.buffer().char_count() == 0 && state.borrow().files().is_empty() {
                        let mut s = state.borrow_mut();
                        s.files.insert(tab, files);
                        s.files_changed = true;
                        input.buffer().set_text(&original);
                    }
                } else if let Ok((draft, attached)) = chat::attachment::load_draft(store, Some(id))
                    && draft.is_empty()
                    && attached.is_empty()
                    && let Err(e) = chat::attachment::save_draft(store, Some(id), &original, &files)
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
        ended
    }
}

/// The owner's last message when AssCode did not send it.
fn not_sent(messages: &[chat::Message]) -> Option<String> {
    let [.., yours, reply] = messages else { return None };
    (yours.role == "you" && reply.role == "error" && reply.text.starts_with("Not sent:")).then(|| yours.text.clone())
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

pub(super) fn spawn_worker(store: &Path, id: &str, turn: u32) -> anyhow::Result<Child> {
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
}
