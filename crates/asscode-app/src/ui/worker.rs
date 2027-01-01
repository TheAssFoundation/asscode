//! The thread behind the window: it owns the backend, carries out requests and sends back what changed.
use crate::backend::{Action, Backend, View, is_task_page};
use anyhow::Result;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

pub(super) enum Request {
    Navigate(i32),
    Select(String),
    Refresh,
    Act(Action),
    /// Window closing: stop an idle supervisor this window started, then acknowledge.
    Shutdown(Sender<()>),
}

pub(super) struct Update {
    pub(super) page: i32,
    pub(super) view: Option<View>,
    pub(super) notice: Option<Result<String>>,
    pub(super) completed_action: bool,
    pub(super) starting: bool,
    pub(super) close_composer: bool,
    pub(super) providers: Option<Vec<asscode_providers::Status>>,
    /// Work in progress, sent when it changes (the title bar's progress bar).
    pub(super) busy: Option<crate::backend::Busy>,
}

pub(super) fn worker(mut backend: Backend, requests: Receiver<Request>, updates: Sender<Update>) {
    let mut previous: Option<View> = None;
    // Every opening and every Refresh asks for new plan limits, not the meter's last ones.
    let mut recheck = Some(asscode_providers::admission::recheck());
    // Startup: the supervisor runs whenever the app is open; providers and handoffs are found automatically.
    let mut startup = Some(match backend.autostart() {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Ok("Supervisor online.".into()),
        Err(error) => Err(error),
    });
    let _ = backend.import_roots();
    let mut providers = backend.detect_providers().ok().map(|()| backend.providers.clone());
    // What the sidebar last showed (online, starting): any change is sent at once, on every page.
    let mut shown_state = None;
    let mut shown_busy = None;
    let mut next_auto = std::time::Instant::now();
    let mut next_restart = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let mut notice = startup.take();
        let mut completed_action = false;
        let mut close_composer = false;
        let force = match requests.recv_timeout(Duration::from_millis(650)) {
            Ok(Request::Shutdown(done)) => {
                let _ = backend.apply(Action::Shutdown);
                let _ = done.send(());
                break;
            }
            Ok(Request::Navigate(page)) => {
                backend.navigate(page);
                true
            }
            Ok(Request::Select(key)) => {
                backend.select(key);
                true
            }
            Ok(Request::Refresh) => {
                recheck = Some(asscode_providers::admission::recheck());
                if let Err(error) = backend.import_roots() {
                    notice = Some(Err(error));
                }
                match backend.detect_providers() {
                    Ok(()) => providers = Some(backend.providers.clone()),
                    Err(error) => notice = Some(Err(error)),
                }
                true
            }
            // Remembering a checkbox is not an operator action: no notice, and it never holds up other actions.
            Ok(Request::Act(Action::RememberTools(on))) => {
                if let Err(error) = backend.apply(Action::RememberTools(on)) {
                    notice = Some(Err(error));
                }
                true
            }
            // The Folders page already said what it did; only a failure to open its policy is news.
            Ok(Request::Act(Action::Folders(policy))) => {
                if let Err(error) = backend.apply(Action::Folders(policy)) {
                    notice = Some(Err(error));
                }
                true
            }
            Ok(Request::Act(action)) => {
                if matches!(
                    action,
                    Action::AutoAssign(_)
                        | Action::AutoModel(_)
                        | Action::PriorityFolder { .. }
                        | Action::Service(true)
                ) {
                    next_auto = std::time::Instant::now();
                }
                let composing = matches!(action, Action::Local { .. } | Action::TaskJson(_));
                let result = backend.apply(action);
                close_composer = composing && result.is_ok();
                notice = Some(result);
                completed_action = true;
                true
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => false,
        };
        // A newer supervisor message replaces an older one (at launch "Starting supervisor…" is still waiting when the
        // supervisor comes online); only an error is kept in front of it.
        match backend.lifecycle_notice() {
            Ok(Some(text)) if !matches!(notice, Some(Err(_))) => notice = Some(Ok(text)),
            Err(error) => notice = Some(Err(error)),
            _ => {}
        }
        // Restart a supervisor that went away on its own (at most every 3 seconds, never after the owner's Stop).
        if std::time::Instant::now() >= next_restart {
            next_restart = std::time::Instant::now() + Duration::from_secs(3);
            match backend.keep_running() {
                Ok(Some(text)) if !matches!(notice, Some(Err(_))) => notice = Some(Ok(text)),
                Err(error) => notice = Some(Err(error)),
                _ => {}
            }
        }
        let auto_changed = if std::time::Instant::now() >= next_auto {
            next_auto = std::time::Instant::now() + Duration::from_secs(3);
            backend.poll_auto()
        } else {
            false
        };
        let busy_now = backend.busy();
        let busy = (shown_busy != Some(busy_now)).then_some(busy_now);
        shown_busy = Some(busy_now);
        let state = (backend.supervisor_online(), backend.starting);
        let state_changed = shown_state != Some(state);
        shown_state = Some(state);
        // Queue and command approvals can change independently of this window; the supervisor's state is shown at
        // once on every page.
        let force = force || state_changed || (auto_changed && backend.page == 1);
        // The answer to a recheck arrives seconds later: show it on whichever page is open.
        let force = force
            || (recheck.is_some()
                && previous.as_ref().is_some_and(|view| view.meters != asscode_providers::admission::meters()));
        if recheck.as_mut().is_some_and(|recheck| !recheck.follow()) {
            recheck = None;
        }
        let view = if force || backend.page == 2 || is_task_page(backend.page) {
            match backend.view() {
                Ok(view) if force || previous.as_ref() != Some(&view) => {
                    previous = Some(view.clone());
                    Some(view)
                }
                Ok(_) => None,
                Err(error) => {
                    notice = Some(Err(error));
                    None
                }
            }
        } else {
            None
        };
        if (notice.is_some() || view.is_some() || completed_action || providers.is_some() || busy.is_some())
            && updates
                .send(Update {
                    page: backend.page,
                    view,
                    notice,
                    completed_action,
                    starting: backend.starting,
                    close_composer,
                    providers: providers.take(),
                    busy,
                })
                .is_err()
        {
            break;
        }
    }
}
