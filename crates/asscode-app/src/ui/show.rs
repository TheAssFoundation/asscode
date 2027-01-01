//! What the worker sent, shown in the window.
use super::{
    Controls, Statuses, colour_diff,
    compose::{Compose, Openers},
    handoffs::Handoffs,
    list_item,
    rail::{Rail, fill_meters},
    tasks::Tasks,
    worker::Update,
};
use crate::{backend::*, widgets::show_notice};
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc};

pub(super) struct Widgets {
    pub(super) controls: Rc<RefCell<Controls>>,
    pub(super) stack: gtk::Stack,
    pub(super) notice: gtk::Label,
    pub(super) providers: Statuses,
    pub(super) away: Statuses,
    pub(super) rail: Rail,
    pub(super) working: gtk::Spinner,
    /// The line under the page's heading.
    pub(super) summary: gtk::Label,
    pub(super) openers: Openers,
    pub(super) tasks: Tasks,
    pub(super) handoffs: Handoffs,
    pub(super) compose: Compose,
    pub(super) refresh_chat_providers: Rc<dyn Fn()>,
    pub(super) shown_meters: RefCell<Vec<asscode_providers::admission::Meter>>,
}

impl Widgets {
    pub(super) fn clear(&self) {
        self.visible(0, &View::default());
        self.tasks.detail_title.set_text("Task details");
    }

    fn visible(&self, page: i32, view: &View) {
        let queue = is_task_page(page);
        self.tasks.scroll.set_visible(page != 3 && page != PAGE_USAGE && page != PAGE_GITHUB);
        self.openers.local.set_visible(queue || page == 1);
        self.openers.task_json.set_visible(page == PAGE_QUEUE);
        self.openers.queue_brief.set_visible(page == 1 && view.selection.starts_with("file:"));
        self.tasks.files.set_visible(page == 1 || page == 3 || queue && view.can_attach);
        self.handoffs.root.set_visible(page == 1);
        self.tasks.attach.set_visible(queue && view.can_attach);
        self.tasks.merge.set_visible(view.branch && view.can_review);
        self.tasks.discard.set_visible(view.branch);
        self.tasks.approve.set_visible(queue && view.can_review && !view.branch);
        self.tasks.revise.set_visible(queue && view.can_review);
        self.tasks.steer.set_visible(queue && view.can_steer);
        self.tasks.reason.set_placeholder_text(Some(if view.can_steer {
            "Correction for the running job, or reason to cancel"
        } else {
            "Reason for the decision"
        }));
        self.tasks.archive.set_visible(queue && view.can_archive);
        self.tasks.retry.set_visible(queue && view.can_resume);
        self.tasks.cancel.set_visible(queue && view.can_cancel && !view.branch);
        self.tasks.undo.set_visible(queue && view.undoable > 0);
        self.tasks.continue_chat.set_visible(queue && view.can_continue);
        self.tasks.evidence.set_visible(queue && !view.selection.is_empty());
        self.tasks.videos.set_visible(queue && view.videos > 0);
        self.tasks.review.set_visible((queue || page == 1) && !view.review_page.is_empty());
        if !view.review_page.is_empty() {
            self.tasks.review.set_tooltip_text(Some(&format!("Opens {} in your browser", view.review_page)));
        }
        self.tasks.allow.set_visible(page == 2 && view.can_decide);
        self.tasks.deny.set_visible(page == 2 && view.can_decide);
        self.tasks.reason.set_visible(
            (queue && (view.can_review || view.can_archive || view.can_resume || view.can_cancel))
                || page == 2 && view.can_decide,
        );
        self.tasks.progress.set_visible(queue && !view.selection.is_empty());
    }

    fn update(&self, view: View, starting: bool) {
        let controller = &self.controls;
        let mut control = controller.borrow_mut();
        self.visible(control.page, &view);
        if control.view.rows != view.rows || control.view.selection != view.selection {
            let replace = control.view.rows != view.rows;
            control.render_selection = true;
            drop(control);
            if replace {
                while let Some(child) = self.tasks.list.first_child() {
                    self.tasks.list.remove(&child);
                }
                for row in &view.rows {
                    self.tasks.list.append(&list_item(row));
                }
            }
            let selected = view
                .rows
                .iter()
                .position(|row| row.key == view.selection)
                .and_then(|index| self.tasks.list.row_at_index(index as i32));
            self.tasks.list.select_row(selected.as_ref());
            control = controller.borrow_mut();
            control.render_selection = false;
        }
        // Plan bars only for providers that are signed in; a provider signed in or out changes them at once.
        let signed_in: Vec<asscode_providers::Provider> = self
            .providers
            .borrow()
            .iter()
            .filter_map(|status| asscode_providers::Provider::parse(&status.provider).ok())
            .collect();
        let meters = asscode_providers::admission::meters_for(&view.meters, &signed_in);
        if *self.shown_meters.borrow() != meters {
            fill_meters(&self.rail.meters, &meters, false);
            fill_meters(&self.tasks.usage_meters, &meters, true);
            self.shown_meters.replace(meters);
        }
        self.tasks.usage_meters.set_visible(control.page == PAGE_USAGE);
        self.tasks.detail_title.set_text(&view.title);
        self.tasks.detail_status.set_text(&view.subtitle);
        if control.view.detail != view.detail {
            let buffer = self.tasks.output_view.buffer();
            buffer.set_text(&view.detail);
            colour_diff(&buffer);
        }
        let state_text = if view.online {
            "Supervisor online"
        } else if starting {
            "Supervisor starting"
        } else {
            "Supervisor stopped"
        };
        self.rail.service.set_icon_name(if view.online {
            "media-playback-stop-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
        self.rail.service.set_tooltip_text(Some(&format!(
            "{} — click to {}",
            state_text,
            if view.online { "stop" } else { "start" }
        )));
        self.rail.service_state.set_text(state_text);
        let heading = match control.page {
            PAGE_QUEUE | PAGE_REVIEW | PAGE_HISTORY => {
                format!("{} running  •  {} queued  •  {} need you in Review", view.running, view.queued, view.review)
            }
            1 => "The briefs in your high, normal and low priority folders, and automatic assignment.".into(),
            2 => "Allow or deny the exact sandbox command.".into(),
            3 => "The folders models may work in. Nothing else on your computer is visible to them.".into(),
            PAGE_SETTINGS => "What models may do beyond the workspace. All off by default.".into(),
            PAGE_GITHUB => {
                "Issues and pull requests, clone, and pushes you approve. Models have no access to this.".into()
            }
            PAGE_CHAT => "Talk to a model. Each tab is one conversation it remembers.".into(),
            PAGE_USAGE => "Usage Meter readings for Claude and OpenAI.".into(),
            PAGE_MEMORY => "What models remember about each workspace between sessions.".into(),
            PAGE_FAILURES => "What keeps going wrong, counted by AssCode itself.".into(),
            _ => String::new(),
        };
        self.summary.set_text(&heading);
        if is_task_page(control.page)
            && let Some(row) = view.rows.iter().find(|row| row.key == view.selection)
        {
            if row.state == "running" || row.state == "starting" {
                self.tasks.progress.pulse();
            } else if let Some((done, total)) = row.subtitle.split(' ').next().and_then(|steps| steps.split_once('/')) {
                let done = done.parse::<f64>().unwrap_or_default();
                let total = total.parse::<f64>().unwrap_or(1.0);
                self.tasks.progress.set_fraction((done / total.max(1.0)).clamp(0.0, 1.0));
            }
            self.tasks.progress.set_text(Some(&row.subtitle));
        }
        control.view = view;
    }

    pub(super) fn receive(&self, update: Update) {
        let working = &self.working;
        if let Some(busy) = update.busy {
            working.set_visible(busy.any());
            working.set_spinning(busy.any());
            working.set_tooltip_text(busy.any().then(|| busy.describe()).as_deref());
        }
        if let Some(list) = update.providers {
            self.compose.offer(&self.providers, &self.away, list);
            (self.refresh_chat_providers)();
            self.rail.provider_summary.set_text(&self.compose.summary(&self.providers));
        }
        if update.completed_action {
            self.controls.borrow_mut().loading = false;
        }
        if let Some(message) = update.notice {
            show_notice(&self.notice, message);
        }
        if update.close_composer {
            // A queued job is active work: show it in the Work queue.
            if let Some(queue) = self.rail.button(PAGE_QUEUE) {
                queue.set_active(true);
            }
            self.stack.set_visible_child_name("browser");
            self.compose.title.set_text("");
            self.compose.input.buffer().set_text("");
        }
        if let Some(view) = update.view
            && self.controls.borrow().page == update.page
        {
            self.compose.show(&view);
            self.handoffs.show(&self.providers, &view, update.page == 1);
            self.update(view, update.starting);
        }
    }
}
