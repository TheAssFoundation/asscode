//! The page behind Work queue, Review, History, Handoffs, Approvals and Usage: a list, and the details and decisions of
//! what is selected in it.
use super::{Desk, choose_file, open_in_browser, open_videos, rail::Rail, worker::Request};
use crate::{
    backend::{Action, PAGE_CHAT},
    widgets::*,
};
use gtk::{gio, prelude::*};
use std::rc::Rc;

pub(super) struct Tasks {
    pub(super) list: gtk::ListBox,
    pub(super) scroll: gtk::ScrolledWindow,
    pub(super) work: crate::fit::Split,
    pub(super) detail_title: gtk::Label,
    pub(super) detail_status: gtk::Label,
    pub(super) progress: gtk::ProgressBar,
    pub(super) output_view: gtk::TextView,
    pub(super) usage_meters: gtk::Box,
    pub(super) files: gtk::Box,
    pub(super) reason: gtk::Entry,
    pub(super) attach: gtk::Button,
    pub(super) merge: gtk::Button,
    pub(super) discard: gtk::Button,
    pub(super) approve: gtk::Button,
    pub(super) revise: gtk::Button,
    pub(super) steer: gtk::Button,
    pub(super) archive: gtk::Button,
    pub(super) retry: gtk::Button,
    pub(super) cancel: gtk::Button,
    pub(super) undo: gtk::Button,
    pub(super) continue_chat: gtk::Button,
    pub(super) evidence: gtk::Button,
    pub(super) videos: gtk::Button,
    pub(super) review: gtk::Button,
    pub(super) allow: gtk::Button,
    pub(super) deny: gtk::Button,
}

/// `sessions` is the Handoffs page's own part, between the details and the text.
pub(super) fn build(desk: &Desk, sessions: &gtk::Box) -> Tasks {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).build();
    list.set_widget_name("records");
    let scroll = gtk::ScrolledWindow::builder()
        .min_content_width(120)
        .min_content_height(90)
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    scroll.set_margin_end(5);
    let details = vertical(7);
    margins(&details, 11);
    let card = vertical(0);
    card.set_hexpand(true);
    card.set_vexpand(true);
    card.append(&details);
    card.set_margin_start(5);
    // The list beside the details, or above them in a narrow window. The divider can be dragged.
    let work = crate::fit::Split::new(&scroll, &card);
    desk.add_page(&work.paned, "browser");
    let detail_title = label("", "detail-title");
    let detail_status = label("", "muted");
    let progress = gtk::ProgressBar::builder().show_text(true).build();
    details.append(&detail_title);
    details.append(&detail_status);
    details.append(&progress);
    let usage_meters = vertical(10);
    usage_meters.set_widget_name("usage-meters");
    details.append(&usage_meters);

    // No typed paths: folders and files come from the standard GTK dialogs, everything else from the selection.
    let files = vertical(6);
    let files_top = horizontal(5);
    let attach = gtk::Button::with_label("Attach gameplay evidence…");
    files_top.append(&attach);
    files.append(&files_top);
    files.append(sessions);
    details.append(&files);
    let (output, output_view) = editor(true);
    output_view.set_widget_name("record-detail");
    details.append(&output);
    let reason = entry("Reason for the decision");
    reason.set_widget_name("reason");
    details.append(&reason);
    let decisions = horizontal(6);
    details.append(&decisions);
    let merge = gtk::Button::with_label("Merge");
    let discard = gtk::Button::with_label("Discard");
    let approve = gtk::Button::with_label("Approve");
    let revise = gtk::Button::with_label("Request revision");
    revise.set_tooltip_text(Some("Requeue the last step with your feedback and keep the earlier evidence"));
    let steer = gtk::Button::with_label("Send correction");
    steer.set_widget_name("steer-job");
    steer.set_tooltip_text(Some("Deliver at the next AssCode tool result, or on retry if this answer ends first"));
    let archive = gtk::Button::with_label("Archive");
    let retry = gtk::Button::with_label("Retry step");
    let cancel = gtk::Button::with_label("Cancel task");
    let evidence = gtk::Button::with_label("Open evidence page");
    evidence.set_widget_name("open-evidence");
    evidence.set_tooltip_text(Some(
        "A self-contained HTML page with the answer, tool calls, tracked changes and caveats, opened in your browser",
    ));
    let review = gtk::Button::with_label("Open review page");
    review.set_widget_name("open-review");
    review.set_tooltip_text(Some("The brief's review page (from the handoff ledger), opened in your browser"));
    let videos = gtk::Button::with_label("Open videos");
    videos.set_widget_name("open-videos");
    videos.set_tooltip_text(Some("Play the videos this job made in your system video player"));
    let continue_chat = gtk::Button::with_label("Continue in chat");
    continue_chat.set_widget_name("continue-chat");
    continue_chat
        .set_tooltip_text(Some("Open a chat with the same model that already knows this job's request and answer"));
    let undo = gtk::Button::with_label("Undo file changes");
    undo.set_widget_name("undo-changes");
    undo.add_css_class("destructive-action");
    let allow = gtk::Button::with_label("Allow once");
    allow.set_widget_name("allow-command");
    let deny = gtk::Button::with_label("Deny");
    for button in [
        &merge,
        &discard,
        &approve,
        &revise,
        &steer,
        &archive,
        &retry,
        &cancel,
        &evidence,
        &review,
        &videos,
        &continue_chat,
        &undo,
        &allow,
        &deny,
    ] {
        decisions.append(button);
    }
    Tasks {
        list,
        scroll,
        work,
        detail_title,
        detail_status,
        progress,
        output_view,
        usage_meters,
        files,
        reason,
        attach,
        merge,
        discard,
        approve,
        revise,
        steer,
        archive,
        retry,
        cancel,
        undo,
        continue_chat,
        evidence,
        videos,
        review,
        allow,
        deny,
    }
}

impl Tasks {
    pub(super) fn connect(&self, desk: &Desk, rail: &Rail, open_chat: Rc<dyn Fn(String)>) {
        let Tasks { list, reason, attach, merge, discard, approve, revise, steer, archive, .. } = self;
        let Tasks { retry, cancel, undo, continue_chat, evidence, videos, review, allow, deny, .. } = self;
        let Desk { win, store, controls, send, notice, .. } = desk;
        let dispatch = desk.dispatch();
        {
            let store = store.clone();
            let state = Rc::clone(controls);
            let notice = notice.clone();
            evidence.connect_clicked(move |_| {
                let key = state.borrow().view.selection.clone();
                show_notice(
                    &notice,
                    asscode_core::evidence::task_page(&store, &key).and_then(|page| open_in_browser(&page)),
                );
            });
        }
        {
            let store = store.clone();
            let state = Rc::clone(controls);
            let notice = notice.clone();
            videos.connect_clicked(move |_| {
                let key = state.borrow().view.selection.clone();
                show_notice(&notice, open_videos(&asscode_core::evidence::videos(&store, &key)));
            });
        }
        {
            let state = Rc::clone(controls);
            let notice = notice.clone();
            review.connect_clicked(move |_| {
                let page = state.borrow().view.review_page.clone();
                show_notice(&notice, open_in_browser(std::path::Path::new(&page)));
            });
        }
        {
            let store = store.clone();
            let state = Rc::clone(controls);
            let notice = notice.clone();
            let chat_nav = rail.button(PAGE_CHAT);
            continue_chat.connect_clicked(move |_| {
                let key = state.borrow().view.selection.clone();
                match asscode_core::chat::from_task(&store, &key) {
                    Ok(chat) => {
                        if let Some(chat_nav) = &chat_nav {
                            chat_nav.set_active(true);
                        }
                        open_chat(chat.id);
                        notice.set_text("This chat continues the job: write what you want next.");
                    }
                    Err(error) => show_notice(&notice, Err(error)),
                }
            });
        }
        let choose = send.clone();
        let selecting = Rc::clone(controls);
        let selected_reason = reason.clone();
        list.connect_row_selected(move |_, row| {
            if selecting.borrow().render_selection {
                return;
            }
            if let Some(row) = row {
                let key = row.widget_name().to_string();
                selected_reason.set_text("");
                let _ = choose.send(Request::Select(key));
            }
        });
        for (button, decision) in [
            (&merge, "merge"),
            (&discard, "discard"),
            (&approve, "approve"),
            (&revise, "revise"),
            (&steer, "steer"),
            (&archive, "archive"),
            (&retry, "resume"),
            (&cancel, "cancel"),
        ] {
            let send_action = dispatch.clone();
            let reason = reason.clone();
            let state = Rc::clone(controls);
            button.connect_clicked(move |_| {
                let key = state.borrow().view.selection.clone();
                send_action(Action::TaskDecision { key, decision: decision.into(), reason: reason.text().to_string() })
            });
        }
        let send_action = dispatch.clone();
        let state = Rc::clone(controls);
        let parent = win.clone();
        undo.connect_clicked(move |_| {
        let (key, count) = {
            let state = state.borrow();
            (state.view.selection.clone(), state.view.undoable)
        };
        let send_action = send_action.clone();
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(format!("Undo {count} file change(s) made by this task?"))
            .detail("Files are put back exactly as they were before the model wrote them, and files it created are removed. \
                     If you edited any of them since, nothing is undone and you are told which file.")
            .buttons(["Cancel", "Undo changes"])
            .cancel_button(0)
            .default_button(0)
            .build();
        dialog.choose(Some(&parent), gio::Cancellable::NONE, move |choice| {
            if choice == Ok(1) {
                send_action(Action::Undo { key: key.clone() });
            }
        });
    });
        for (button, allowed) in [(&allow, true), (&deny, false)] {
            let send_action = dispatch.clone();
            let reason = reason.clone();
            let state = Rc::clone(controls);
            button.connect_clicked(move |_| {
                let key = state.borrow().view.selection.clone();
                send_action(Action::Approval { key, allow: allowed, reason: reason.text().to_string() })
            });
        }
        let send_action = dispatch.clone();
        let state = Rc::clone(controls);
        let parent = win.clone();
        attach.connect_clicked(move |_| {
            let key = state.borrow().view.selection.clone();
            let send_action = send_action.clone();
            choose_file(&parent, "Trusted gameplay evidence report", &["*.json"], move |path| {
                send_action(Action::Attach { key: key.clone(), path })
            });
        });
    }
}
