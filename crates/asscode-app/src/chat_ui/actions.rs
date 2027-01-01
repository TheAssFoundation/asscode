//! The row under the message box: what can be done with the open chat, and what it is doing.
use super::*;

pub(super) struct Actions {
    pub(super) send: gtk::Button,
    stop: gtk::Button,
    pub(super) recover: gtk::Button,
    changes: gtk::ToggleButton,
    review: gtk::Button,
    evidence: gtk::Button,
    videos: gtk::Button,
    undo: gtk::Button,
    hint: gtk::Label,
    working: gtk::Spinner,
}

impl Actions {
    pub(super) fn new(inner: &gtk::Box) -> Self {
        let actions = crate::fit::row(6);
        // Icon-only buttons: each tooltip says what the button does, and it is the accessible name too.
        let send = icon_button("mail-send-symbolic", "Send (Ctrl+Enter)");
        send.set_widget_name("chat-send");
        send.add_css_class("suggested-action");
        let stop = icon_button("media-playback-stop-symbolic", "Stop the answer");
        stop.set_widget_name("chat-stop");
        let recover = icon_button("document-open-symbolic", "Load the queued messages back into the box");
        recover.set_visible(false);
        let changes = gtk::ToggleButton::new();
        changes.set_child(Some(&gtk::Image::from_icon_name("view-dual-symbolic")));
        changes.set_tooltip_text(Some("Show file changes"));
        changes.set_widget_name("chat-changes");
        let review = icon_button("go-next-symbolic", "Next agent: hand this chat to a fresh agent");
        review.set_widget_name("chat-review");
        let evidence = icon_button(
            "x-office-document-symbolic",
            "The whole chat with tool calls and tracked changes as one HTML page, opened in your browser",
        );
        evidence.set_widget_name("chat-evidence");
        let videos =
            icon_button("video-x-generic-symbolic", "Play the videos this chat made in your system video player");
        videos.set_widget_name("chat-videos");
        let undo = icon_button("edit-undo-symbolic", "Undo file changes");
        undo.set_widget_name("chat-undo");
        undo.add_css_class("destructive-action");
        let hint = label("Ctrl+Enter sends.", "muted");
        hint.set_widget_name("chat-hint");
        // While this chat answers, a spinner stands beside the status words.
        let working = gtk::Spinner::new();
        working.set_widget_name("chat-working");
        working.set_visible(false);
        let status = gtk::Overlay::new();
        status.set_widget_name("chat-status");
        status.set_hexpand(true);
        status.set_valign(gtk::Align::Center);
        hint.set_hexpand(true);
        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        status_row.append(&working);
        status_row.append(&hint);
        status.set_child(Some(&status_row));
        for widget in [
            send.upcast_ref::<gtk::Widget>(),
            stop.upcast_ref(),
            recover.upcast_ref(),
            changes.upcast_ref(),
            evidence.upcast_ref(),
            review.upcast_ref(),
            videos.upcast_ref(),
            undo.upcast_ref(),
            status.upcast_ref(),
        ] {
            actions.append(widget);
        }
        inner.append(&actions);
        Self { send, stop, recover, changes, review, evidence, videos, undo, hint, working }
    }

    pub(super) fn connect(&self, page: &Page, parent: &gtk::ApplicationWindow) {
        let Self { stop, changes, undo, evidence, videos, .. } = self;
        let Page { state, store, notice } = page;
        let active_chat = page.active_chat();
        {
            let state = Rc::clone(state);
            let store = store.clone();
            let active_chat = active_chat.clone();
            let notice = notice.clone();
            stop.connect_clicked(move |_| {
                let Some(id) = active_chat() else { return };
                let Some(mut child) = state.borrow_mut().workers.remove(&id) else {
                    notice.set_text("That answer was started by another window; it will finish on its own.");
                    return;
                };
                // The worker leads its own process group: end the turn and the CLI it started.
                let group = child.id() as i32;
                unsafe {
                    libc::killpg(group, libc::SIGTERM);
                }
                let _ = child.wait();
                // Also clears the worker's marker, so the turn does not look cut off and is not continued.
                let _ = chat::stopped(&store, &id);
                state.borrow_mut().shown = None;
            });
        }
        {
            let state = Rc::clone(state);
            changes.connect_toggled(move |button| {
                let mut state = state.borrow_mut();
                state.showing_changes = button.is_active();
                state.shown = None;
            });
        }
        {
            let store = store.clone();
            let active_chat = active_chat.clone();
            let notice = notice.clone();
            let state = Rc::clone(state);
            let parent = parent.clone();
            undo.connect_clicked(move |_| {
            let Some(id) = active_chat() else { return };
            let count = chat::undoable(&store, &id);
            let dialog = gtk::AlertDialog::builder()
                .modal(true)
                .message(format!("Undo {count} tracked file change(s) made in this chat?"))
                .detail(
                    "Files are put back exactly as they were before the model changed them, and files it created are removed. \
                     If you edited any of them since, nothing is undone and you are told which file.",
                )
                .buttons(["Cancel", "Undo changes"])
                .cancel_button(0)
                .default_button(0)
                .build();
            let store = store.clone();
            let notice = notice.clone();
            let state = Rc::clone(&state);
            dialog.choose(Some(&parent), gio::Cancellable::NONE, move |choice| {
                if choice == Ok(1) {
                    notice.set_text(&match chat::undo(&store, &id) {
                        Ok(report) => format!("Undone: {} restored, {} removed.", report.restored.len(), report.removed.len()),
                        Err(error) => format!("Nothing was undone: {error:#}"),
                    });
                    state.borrow_mut().shown = None;
                }
            });
        });
        }

        {
            let store = store.clone();
            let active_chat = active_chat.clone();
            let notice = notice.clone();
            evidence.connect_clicked(move |_| {
                let Some(id) = active_chat() else { return };
                notice.set_text(&match asscode_core::evidence::chat_page(&store, &id)
                    .and_then(|page| crate::ui::open_in_browser(&page))
                {
                    Ok(text) => text,
                    Err(error) => format!("{error:#}"),
                });
            });
        }

        {
            let store = store.clone();
            let active_chat = active_chat.clone();
            let notice = notice.clone();
            videos.connect_clicked(move |_| {
                let Some(id) = active_chat() else { return };
                notice.set_text(&match crate::ui::open_videos(&asscode_core::evidence::videos(&store, &id)) {
                    Ok(text) => text,
                    Err(error) => format!("{error:#}"),
                });
            });
        }
    }

    /// "Next agent", also through the notification's `review` action.
    pub(super) fn connect_review(
        &self,
        page: &Page,
        parent: &gtk::ApplicationWindow,
        root: &gtk::Box,
        open: &Rc<dyn Fn(String)>,
    ) {
        let active_chat = page.active_chat();
        let Page { state, store, notice } = page.clone();
        let action = gio::SimpleAction::new("review", Some(glib::VariantTy::STRING));
        if let Some(app) = parent.application() {
            app.add_action(&action);
        }
        let (show, shared, feedback, window) = (open.clone(), store.clone(), notice.clone(), parent.downgrade());
        let page = root.downgrade();
        action.connect_activate(move |_, value| {
            let Some(parent) = window.upgrade() else { return };
            let Some(reference) = value.and_then(|v| v.str()) else { return };
            match chat::review::resolve(&shared, reference) {
                Ok((report, chat)) => {
                    if let Some(page) = page.upgrade()
                        && let Some(stack) = page.ancestor(gtk::Stack::static_type()).and_downcast::<gtk::Stack>()
                    {
                        stack.set_visible_child_name("chat");
                    }
                    show(report.id.clone());
                    reviewer::choose(&parent, &shared, &state, &feedback, report, chat);
                }
                Err(e) => feedback.set_text(&format!("Cannot open review: {e:#}")),
            }
        });
        self.review.connect_clicked(move |_| {
            let Some(id) = active_chat() else {
                notice.set_text("Choose a completed chat first");
                return;
            };
            match asscode_core::evidence::chat_page(&store, &id).and_then(|_| chat::review::current(&store, &id)) {
                Ok(r) => action.activate(Some(&r.to_variant())),
                Err(e) => notice.set_text(&format!("No completed report: {e:#}")),
            }
        });
    }

    /// The buttons that make sense now, and the status words. `open`: a tab is open, also one without a chat yet.
    pub(super) fn show(&self, page: &Page, open: bool, chat: Option<&chat::Chat>, busy: bool) {
        let Self { send, stop, recover, changes, evidence, videos, undo, hint, working, .. } = self;
        let Page { state, store, .. } = page;
        let undoable = chat.map_or(0, |chat| chat::undoable(store, &chat.id));
        send.set_sensitive(open);
        send.set_tooltip_text(Some(if busy {
            "Queue: waits until this answer finishes, never interrupts the model"
        } else {
            "Send (Ctrl+Enter)"
        }));
        stop.set_visible(busy);
        undo.set_visible(undoable > 0 && !busy);
        evidence.set_visible(chat.is_some());
        // Counted only when the conversation changes (not on every refresh).
        if state.borrow().shown.is_none() || std::mem::take(&mut state.borrow_mut().recount_videos) {
            videos.set_visible(chat.is_some_and(|chat| !asscode_core::evidence::videos(store, &chat.id).is_empty()));
        }
        let checking = busy
            && chat
                .and_then(|chat| chat::turns(store, &chat.id).pop())
                .is_some_and(|(_, dir)| dir.join(asscode_providers::CHECKING).exists());
        let delivery = chat.and_then(|chat| chat::delivery(store, &chat.id));
        let status = if let Some(status) = delivery {
            status
        } else if checking {
            "Safety check before the first answer… (Stop ends it)"
        } else if busy {
            "Answering… (Stop ends it)"
        } else {
            ""
        };
        let count = chat.map_or(Ok(0), |chat| chat::queued_count(store, &chat.id));
        recover.set_visible(!busy && matches!(count, Ok(1..)));
        let queue = match count {
            Ok(0) => String::new(),
            Ok(n) if busy => format!(" {n} queued or in progress."),
            Ok(n) => format!(" {n} paused. Load queued to review."),
            Err(e) => format!(" Could not read queue: {e}"),
        };
        hint.set_text(format!("Ctrl+Enter sends. {status}{queue}").trim_end());
        working.set_spinning(busy);
        working.set_visible(busy);
        undo.set_tooltip_text(Some(&format!("Undo file changes ({undoable})")));
        changes.set_visible(undoable > 0 || changes.is_active());
    }
}
