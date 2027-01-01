use crate::{
    APP_ID,
    backend::{
        Action, Backend, PAGE_CHAT, PAGE_FAILURES, PAGE_GITHUB, PAGE_HISTORY, PAGE_MEMORY, PAGE_QUEUE, PAGE_REVIEW,
        PAGE_SETTINGS, PAGE_USAGE, Row, View, brief_prompt, is_task_page,
    },
    layout::Layout,
};
use anyhow::{Context, Result};
use gtk::{gio, glib, graphene, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

enum Request {
    Navigate(i32),
    Select(String),
    Refresh,
    Act(Action),
    /// Window closing: stop an idle supervisor this window started, then acknowledge.
    Shutdown(Sender<()>),
}

struct Update {
    page: i32,
    view: Option<View>,
    notice: Option<Result<String>>,
    completed_action: bool,
    starting: bool,
    close_composer: bool,
    providers: Option<Vec<asscode_providers::Status>>,
    /// Work in progress, sent when it changes (the title bar's progress bar).
    busy: Option<crate::backend::Busy>,
}

struct Controls {
    view: View,
    page: i32,
    loading: bool,
    render_selection: bool,
}

fn worker(mut backend: Backend, requests: Receiver<Request>, updates: Sender<Update>) {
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

fn vertical(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

/// A row that breaks onto more lines in a narrow window.
fn horizontal(spacing: i32) -> gtk::Box {
    crate::fit::row(spacing)
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

/// One plan limit as a round gauge. In the rail (`wide` false) the ring alone: its tooltip says whose it is, the share left
/// and the reset time. On the Usage page those stand beside it.
fn meter_row(meter: &asscode_providers::admission::Meter, wide: bool) -> gtk::Widget {
    let name = format!("{} · {}", meter.name, meter.window);
    let left = meter.remaining.map_or_else(|| "no figure".to_string(), |left| format!("{left:.0}% left"));
    let says = [name.as_str(), &left, &meter.note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    if !wide {
        let ring = crate::ring::ring(24, meter.remaining, &says);
        crate::ring::tip_above(&ring, &says);
        return ring.upcast();
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&crate::ring::ring(36, meter.remaining, &says));
    let text = vertical(2);
    text.set_hexpand(true);
    text.append(&label(&name, "meter-name"));
    text.append(&label(
        &[left.as_str(), &meter.note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  •  "),
        "muted",
    ));
    row.append(&text);
    row.upcast()
}

fn fill_meters(target: &gtk::Box, meters: &[asscode_providers::admission::Meter], wide: bool) {
    while let Some(child) = target.first_child() {
        target.remove(&child);
    }
    for meter in meters {
        target.append(&meter_row(meter, wide));
    }
}

fn margins(widget: &impl IsA<gtk::Widget>, amount: i32) {
    widget.set_margin_top(amount);
    widget.set_margin_bottom(amount);
    widget.set_margin_start(amount);
    widget.set_margin_end(amount);
}

fn entry(hint: &str) -> gtk::Entry {
    gtk::Entry::builder().hexpand(true).placeholder_text(hint).build()
}

fn editor(read_only: bool) -> (gtk::ScrolledWindow, gtk::TextView) {
    let view = gtk::TextView::builder()
        .editable(!read_only)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(10)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&view)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(110)
        .build();
    (scroll, view)
}

fn edit_text(view: &gtk::TextView) -> String {
    let buffer = view.buffer();
    buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string()
}

pub(crate) fn show_notice(label: &gtk::Label, result: Result<String>) {
    if result.is_err() {
        label.add_css_class("error-notice");
    } else {
        label.remove_css_class("error-notice");
    }
    label.set_text(&match result {
        Ok(text) => text,
        Err(error) => format!("{error:#}"),
    });
}

fn enqueue(send: &Sender<Request>, control: &RefCell<Controls>, notice: &gtk::Label, action: Action) {
    if control.borrow().loading {
        return;
    }
    if send.send(Request::Act(action)).is_ok() {
        control.borrow_mut().loading = true;
    } else {
        show_notice(notice, Err(anyhow::anyhow!("The desktop worker is unavailable.")));
    }
}

/// A provider and model for automatic work; None is `AUTO_PLAN`.
type ModelChoice = Option<(String, String)>;
/// The first choice of model for automatic work.
const AUTO_PLAN: &str = "Automatic: whichever plan has the most left";

#[cfg(test)]
thread_local!(static TEST_SEND: RefCell<Option<Sender<Request>>> = const { RefCell::new(None) });

/// What a dialog would send (tests cannot drive the file dialogs).
#[cfg(test)]
pub(crate) fn act_for_test(action: Action) {
    TEST_SEND.with(|slot| slot.borrow().as_ref().expect("an open window").send(Request::Act(action)).ok());
}

pub fn open(app: &gtk::Application, store: PathBuf, preview: Option<PathBuf>) -> Result<()> {
    let backend = Backend::open(store.clone())?;
    let layout = Rc::new(RefCell::new(Layout::load(&store)?));
    crate::text_size::apply(layout.borrow().text_size.unwrap_or(crate::text_size::DEFAULT));
    let (send, requests) = mpsc::channel();
    let closer = send.clone();
    #[cfg(test)]
    TEST_SEND.with(|slot| *slot.borrow_mut() = Some(send.clone()));
    let (updates, receive) = mpsc::channel();
    thread::spawn(move || worker(backend, requests, updates));
    let controls =
        Rc::new(RefCell::new(Controls { view: View::default(), page: 0, loading: false, render_selection: false }));

    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title(crate::APP_TITLE)
        .default_width(1136)
        .default_height(738)
        .icon_name(APP_ID)
        .build();
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Refresh this page"));
    refresh.update_property(&[gtk::accessible::Property::Label("Refresh this page")]);
    refresh.set_widget_name("refresh");
    // While a job or a chat answer is running, a spinner in the page toolbar (hidden when idle).
    let working = gtk::Spinner::new();
    working.set_widget_name("working");
    working.set_valign(gtk::Align::Center);
    working.set_visible(false);
    let display = gtk::prelude::WidgetExt::display(&win);
    crate::layout::install_fallback_icons(&display);
    crate::layout::repair_theme(&display);
    crate::layout::request_workspace_blur(&win, &display);

    let shell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    // A permanent narrow icon rail: every nav item is a square icon button with its name as a tooltip. It is as wide as
    // its buttons, and scrolls in a window shorter than itself.
    let sidebar = vertical(0);
    sidebar.add_css_class("sidebar");
    sidebar.add_css_class("rail");
    let side = vertical(8);
    margins(&side, 6);
    side.set_hexpand(false);
    let rail_scroll = crate::fit::page(&side);
    rail_scroll.set_hexpand(false);
    sidebar.append(&rail_scroll);
    // The logo is a picture only; the side panel is no longer hidden or shown.
    let rail_logo = gtk::Image::from_paintable(Some(
        &gtk::gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!("../assets/asscode-128.png")))
            .expect("the built-in logo is a valid PNG"),
    ));
    rail_logo.set_pixel_size(30);
    rail_logo.set_widget_name("rail-logo");
    rail_logo.set_tooltip_text(Some("AssCode"));
    side.append(&rail_logo);
    let mut nav = Vec::new();
    let mut nav_pages = Vec::new();
    let mut nav_names = Vec::new();
    for (page, name, icon) in [
        (PAGE_CHAT, "Chat", "chat-message-new-symbolic"),
        (PAGE_QUEUE, "Work queue", "view-list-symbolic"),
        (PAGE_REVIEW, "Review", "document-edit-symbolic"),
        (PAGE_HISTORY, "History", "document-open-recent-symbolic"),
        (1, "Handoffs", "emblem-shared-symbolic"),
        (2, "Approvals", "emblem-default-symbolic"),
        (3, "Folders", "folder-symbolic"),
        (PAGE_GITHUB, "GitHub", "applications-internet-symbolic"),
        (PAGE_MEMORY, "Memory", "accessories-dictionary-symbolic"),
        (PAGE_FAILURES, "Failures", "dialog-warning-symbolic"),
        (PAGE_USAGE, "Usage", "asscode-usage-symbolic"),
        (PAGE_SETTINGS, "Settings", "emblem-system-symbolic"),
    ] {
        let item = gtk::ToggleButton::new();
        item.set_child(Some(&gtk::Image::from_icon_name(icon)));
        item.set_tooltip_text(Some(name));
        item.update_property(&[gtk::accessible::Property::Label(name)]);
        item.add_css_class("rail-item");
        item.set_halign(gtk::Align::Center);
        item.set_widget_name(&format!("nav-{page}"));
        nav_pages.push(page);
        nav_names.push(name);
        if let Some(first) = nav.first() {
            item.set_group(Some(first));
        }
        side.append(&item);
        nav.push(item);
    }
    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    side.append(&spacer);
    // The rail has no room for text: the supervisor state and provider summary are kept as hidden labels (tests and
    // the Settings page read them); the button shows the state as its icon and tooltip.
    let service_state = label("Supervisor stopped", "muted");
    service_state.set_visible(false);
    let service = gtk::Button::from_icon_name("media-playback-start-symbolic");
    service.set_tooltip_text(Some("Start supervisor"));
    service.add_css_class("rail-item");
    service.set_halign(gtk::Align::Center);
    side.append(&service);
    let provider_summary = label("Finding providers…", "muted");
    provider_summary.set_widget_name("provider-summary");
    provider_summary.set_visible(false);
    side.append(&provider_summary);
    let side_meters = vertical(6);
    side_meters.set_widget_name("side-meters");
    side_meters.set_margin_top(6);
    side.append(&side_meters);
    // A click on the side panel's plan rings opens the Usage page, which has the details (reset times, notes).
    if let Some(usage_nav) =
        nav.iter().zip(&nav_pages).find(|(_, page)| **page == PAGE_USAGE).map(|(item, _)| item.clone())
    {
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| usage_nav.set_active(true));
        side_meters.add_controller(click);
        side_meters.set_cursor_from_name(Some("pointer"));
    }
    shell.append(&sidebar);

    let content = vertical(10);
    content.set_hexpand(true);
    margins(&content, 16);
    shell.append(&content);
    let heading_line = horizontal(8);
    let heading = label("Work queue", "heading");
    heading.set_widget_name("page-heading");
    heading.set_hexpand(true);
    heading_line.append(&heading);
    heading_line.append(&working);
    heading_line.append(&refresh);
    let local = gtk::Button::with_label("New job");
    local.set_widget_name("new-job");
    local.add_css_class("suggested-action");
    let task_json = gtk::Button::with_label("Task JSON");
    let queue_brief = gtk::Button::with_label("Queue this brief");
    queue_brief.set_widget_name("queue-brief");
    queue_brief.add_css_class("suggested-action");
    queue_brief.set_tooltip_text(Some("Send this brief to a model for a written plan you then review"));
    heading_line.append(&task_json);
    heading_line.append(&local);
    heading_line.append(&queue_brief);
    content.append(&heading_line);
    let summary = label("", "muted");
    summary.set_widget_name("page-summary");
    content.append(&summary);
    let notice = label("Ready.", "muted");
    notice.set_widget_name("notice");

    // Each page sizes itself: a window narrower than the widest page still fits the visible one.
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).hhomogeneous(false).build();
    content.append(&stack);
    content.append(&notice);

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
    stack.add_named(&crate::fit::page(&work.paned), Some("browser"));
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
        folder_rows.push((path, choose, clear));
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
    files.append(&sessions);
    let checkpoint_keys: Rc<RefCell<Vec<String>>> = Rc::default();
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

    let composer = vertical(8);
    margins(&composer, 12);
    stack.add_named(&crate::fit::page(&composer), Some("compose"));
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
    let brief_path: Rc<RefCell<Option<String>>> = Rc::default();
    let choices = horizontal(7);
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
    // Set while AssCode itself changes the box (so only the owner's clicks are remembered).
    let remembering_tools = Rc::new(Cell::new(false));
    let seen_tools: Rc<Cell<Option<bool>>> = Rc::default();
    // Only providers AssCode found working on this computer are offered; the others are named with the reason.
    let providers: Rc<RefCell<Vec<asscode_providers::Status>>> = Rc::default();
    let missing: Rc<RefCell<Vec<String>>> = Rc::default();
    let show_models = {
        let providers = Rc::clone(&providers);
        let missing = Rc::clone(&missing);
        let model_names = model_names.clone();
        let provider_note = provider_note.clone();
        move |index: u32| {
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
        }
    };
    let picked = show_models.clone();
    provider_pick.connect_selected_notify(move |widget| picked(widget.selected()));
    let (edit, input) = editor(false);
    input.set_widget_name("job-input");
    composer.append(&edit);
    let save_row = horizontal(7);
    let submit = gtk::Button::with_label("Queue job");
    submit.set_widget_name("submit-job");
    submit.add_css_class("suggested-action");
    let back = gtk::Button::with_label("Back");
    save_row.append(&back);
    // The button says exactly what will happen.
    let label_submit = {
        let submit = submit.clone();
        let provider_pick = provider_pick.clone();
        let model = model.clone();
        let providers = Rc::clone(&providers);
        move || {
            let providers = providers.borrow();
            let status = provider_pick.selected().checked_sub(1).and_then(|index| providers.get(index as usize));
            submit.set_label(&match status {
                Some(status) if status.available => {
                    format!("Queue with {} · {}", status.label, status.model_label(model.selected() as usize))
                }
                Some(status) => format!("{} is unavailable", status.label),
                None => "Choose a provider first".into(),
            });
        }
    };
    let relabel = label_submit.clone();
    provider_pick.connect_selected_notify(move |_| relabel());
    let relabel = label_submit.clone();
    model.connect_selected_notify(move |_| relabel());
    save_row.append(&submit);
    composer.append(&save_row);
    let composing_json = Rc::new(Cell::new(false));

    // Settings: everything off until the owner switches it on; read again whenever the page is shown.
    let settings_view = vertical(10);
    margins(&settings_view, 17);
    let settings_scroll = crate::fit::page(&settings_view);
    stack.add_named(&settings_scroll, Some("settings"));
    settings_view.append(&label("Settings", "detail-title"));
    {
        use gtk::gdk::{Key, ModifierType as Mods};
        let default = (Key::q, Mods::CONTROL_MASK);
        let initial = layout.borrow().quit_shortcut.as_deref().and_then(gtk::accelerator_parse).unwrap_or(default);
        let row = horizontal(10);
        row.append(&gtk::Label::new(Some("Quit AssCode")));
        let current = gtk::ShortcutLabel::new(&gtk::accelerator_name(initial.0, initial.1));
        row.append(&current);
        let change = gtk::ToggleButton::with_label("Change shortcut");
        let reset = gtk::Button::with_label("Reset to Ctrl+Q");
        row.append(&change);
        row.append(&reset);
        settings_view.append(&row);
        let target = win.downgrade();
        let action = gio::SimpleAction::new("quit-asscode", None);
        action.connect_activate(move |_, _| {
            if let Some(window) = target.upgrade() {
                window.close();
            }
        });
        win.add_action(&action);
        let app = app.clone();
        let apply = move |key, mods| {
            let name = gtk::accelerator_name(key, mods);
            current.set_accelerator(&name);
            app.set_accels_for_action("win.quit-asscode", &[&name]);
        };
        apply(initial.0, initial.1);
        let layout = layout.clone();
        let store = store.clone();
        let notice = notice.clone();
        let save = Rc::new(move |key, mods| {
            let mut state = layout.borrow_mut();
            let previous = state.quit_shortcut.take();
            if (key, mods) != default {
                state.quit_shortcut = Some(gtk::accelerator_name(key, mods).to_string());
            }
            if let Err(error) = state.save(&store) {
                state.quit_shortcut = previous;
                show_notice(&notice, Err(error));
            } else {
                apply(key, mods);
            }
        });
        let restore = save.clone();
        reset.connect_clicked(move |_| restore(default.0, default.1));
        change.connect_toggled(|button| {
            button.set_label(if button.is_active() { "Press shortcut · Esc cancels" } else { "Change shortcut" });
        });
        let focus = gtk::EventControllerFocus::new();
        let button = change.downgrade();
        focus.connect_leave(move |_| {
            if let Some(b) = button.upgrade() {
                b.set_active(false);
            }
        });
        change.add_controller(focus);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            if !change.is_active() {
                return glib::Propagation::Proceed;
            }
            let mods = state & gtk::accelerator_get_default_mod_mask();
            let key = key.to_lower();
            if key == Key::Escape {
                change.set_active(false);
            } else if mods.intersects(Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SUPER_MASK)
                && gtk::accelerator_valid(key, mods)
                && !matches!(key, Key::Return | Key::KP_Enter)
            {
                change.set_active(false);
                save(key, mods);
            } else {
                change.set_label("Use Ctrl, Alt or Super · Esc cancels");
            }
            glib::Propagation::Stop
        });
        win.add_controller(keys);
    }
    {
        use crate::text_size;
        let row = horizontal(10);
        row.append(&gtk::Label::new(Some("Text size")));
        let smaller = gtk::Button::with_label("A−");
        smaller.set_widget_name("text-smaller");
        smaller.set_tooltip_text(Some("Smaller text (Ctrl −)"));
        let shown = gtk::Label::new(None);
        shown.set_widget_name("text-size");
        shown.set_width_chars(5);
        let bigger = gtk::Button::with_label("A+");
        bigger.set_widget_name("text-bigger");
        bigger.set_tooltip_text(Some("Bigger text (Ctrl +)"));
        let reset = gtk::Button::with_label("Reset to 100 %");
        reset.set_widget_name("text-reset");
        for widget in [smaller.upcast_ref::<gtk::Widget>(), shown.upcast_ref(), bigger.upcast_ref(), reset.upcast_ref()]
        {
            row.append(widget);
        }
        settings_view.append(&row);
        settings_view.append(&label(
            "Makes all of AssCode's text bigger or smaller, on top of your desktop's font. Ctrl + and Ctrl − work \
             anywhere in the window; Ctrl 0 goes back to 100 %.",
            "muted",
        ));
        let current = Rc::new(std::cell::Cell::new(layout.borrow().text_size.unwrap_or(text_size::DEFAULT)));
        shown.set_label(&format!("{} %", current.get()));
        let set = {
            let layout = layout.clone();
            let store = store.clone();
            let notice = notice.clone();
            let current = current.clone();
            Rc::new(move |percent: u16| {
                let percent = text_size::clamp(percent);
                current.set(percent);
                text_size::apply(percent);
                shown.set_label(&format!("{percent} %"));
                let mut state = layout.borrow_mut();
                state.text_size = (percent != text_size::DEFAULT).then_some(percent);
                if let Err(error) = state.save(&store) {
                    show_notice(&notice, Err(error));
                }
            })
        };
        let change = |bigger: bool| {
            let set = set.clone();
            let current = current.clone();
            move || set(text_size::step(current.get(), bigger))
        };
        let (up, down) = (change(true), change(false));
        bigger.connect_clicked(move |_| up());
        smaller.connect_clicked(move |_| down());
        let back = set.clone();
        reset.connect_clicked(move |_| back(text_size::DEFAULT));
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        type Run = Box<dyn Fn()>;
        let shortcuts: [(&str, Run); 3] = [
            ("<Control>plus|<Control>equal|<Control>KP_Add", Box::new(change(true))),
            ("<Control>minus|<Control>KP_Subtract", Box::new(change(false))),
            ("<Control>0|<Control>KP_0", Box::new(move || set(text_size::DEFAULT))),
        ];
        for (trigger, run) in shortcuts {
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string(trigger),
                Some(gtk::CallbackAction::new(move |_, _| {
                    run();
                    glib::Propagation::Stop
                })),
            ));
        }
        win.add_controller(keys);
    }
    settings_view.append(&label(
        "Everything starts off. Changes apply to new commands. A running command keeps the access it started with.",
        "muted",
    ));
    let toggles: Vec<(gtk::CheckButton, &str)> = [
        ("network", "Network for sandboxed bash commands",
         "Lets sandboxed commands reach the internet, for example to download packages (cargo fetch, pip, npm, git clone). \
          Outgoing only: they can never open a server. While it is off, AssCode asks you when a command needs it."),
        ("desktop", "Commands on my desktop",
         "Lets models request Bash outside the sandbox, for example to start Unreal through unreal-run. These commands \
          run as you, with your files, network, GPU and desktop session. Folder restrictions, hidden paths and Undo \
          do not apply. This setting stays on across restarts until you turn it off. Ordinary Bash stays sandboxed."),
        ("soft_secrets", "Let sandbox programs use secret-looking files",
         "File tools can list names such as .env but won’t show or edit their contents. Sandbox programs can read \
          these files and may print their contents in command output. Your hidden list still applies. When off, \
          secret-looking files are hidden from both."),
        ("external_mcp", "My own MCP servers (for example Unreal EngineWire)",
         "Gives the model the MCP servers listed under [mcp_servers] in the open policy, limited to the tools listed there. \
          They act outside AssCode's sandbox (for example in the Unreal editor), so AssCode cannot undo what they do."),
        ("web", "Web search and pages for models",
         "Lets models search the web and read public web pages (web_search, web_fetch) through a private SearXNG on this \
          machine. Pages on this computer or your home network are never fetched, and models are told web content is \
          untrusted. While it is off, AssCode asks you when a model needs it."),
        ("gpu", "GPU for sandboxed bash commands (Blender, Vulkan, renders, bakes)",
         "Lets sandboxed commands use the graphics card, for example to render in Blender, run a Vulkan tool or bake \
          textures. Commands then also see the system's hardware information (read-only). They share the GPU with \
          everything else on this computer, Unreal included."),
        ("kvm", "KVM for sandboxed guest boots",
         "Allows a VM job to use /dev/kvm for hardware virtualization. Only Bash calls requesting the VM profile \
          get the device. Builds and ordinary sandboxed commands don’t need it."),
        ("announce", "Let models notify me and speak",
         "Lets a model show you a short desktop notification and, when you asked for it, say it aloud (tell_owner; speech \
          needs espeak-ng). At most 3 a minute for each job or chat, always titled \"A model says\", while this window is \
          open. While it is off, AssCode asks you when a model wants to."),
        ("session_logs", "Keep SESSION.md and FILETREE.md up to date",
         "Models with tools keep two files in the workspace root current when they change files: SESSION.md (stage, what was \
          done, next steps) and FILETREE.md (the file tree with a line per file), so the next session can pick up from there."),
    ]
    .into_iter()
    .map(|(key, title, detail)| {
        let row = vertical(2);
        let switch = gtk::CheckButton::with_label(title);
        switch.set_widget_name(&format!("setting-{key}"));
        let explanation = label(detail, "muted");
        explanation.set_wrap(true);
        explanation.set_margin_start(28);
        row.append(&switch);
        row.append(&explanation);
        row.set_margin_top(6);
        settings_view.append(&row);
        (switch, key)
    })
    .collect();
    let loading_settings = Rc::new(Cell::new(false));
    let show_settings = {
        let toggles = toggles.clone();
        let store = store.clone();
        let loading = Rc::clone(&loading_settings);
        move || {
            let current = asscode_store::settings::load(&store);
            loading.set(true);
            for (switch, key) in &toggles {
                switch.set_active(match *key {
                    "network" => current.network,
                    "desktop" => current.desktop,
                    "soft_secrets" => current.soft_secrets,
                    "session_logs" => current.session_logs,
                    "web" => current.web,
                    "gpu" => current.gpu,
                    "kvm" => current.kvm,
                    "announce" => current.announce,
                    "external_mcp" => current.external_mcp,
                    _ => unreachable!("unknown setting: {key}"),
                });
            }
            loading.set(false);
        }
    };
    show_settings();
    for (switch, key) in toggles.iter().cloned() {
        let store = store.clone();
        let notice = notice.clone();
        let loading = Rc::clone(&loading_settings);
        switch.connect_active_notify(move |switch| {
            if loading.get() {
                return;
            }
            let mut current = asscode_store::settings::load(&store);
            match key {
                "network" => current.network = switch.is_active(),
                "desktop" => current.desktop = switch.is_active(),
                "soft_secrets" => current.soft_secrets = switch.is_active(),
                "session_logs" => current.session_logs = switch.is_active(),
                "web" => current.web = switch.is_active(),
                "gpu" => current.gpu = switch.is_active(),
                "kvm" => current.kvm = switch.is_active(),
                "announce" => current.announce = switch.is_active(),
                "external_mcp" => current.external_mcp = switch.is_active(),
                _ => unreachable!("unknown setting: {key}"),
            }
            show_notice(&notice, asscode_store::settings::save(&store, &current).map(|()| "Settings saved.".into()));
        });
    }
    {
        let row = horizontal(10);
        row.append(&gtk::Label::new(Some("Where AssCode keeps its data")));
        let path = label(&store.display().to_string(), "muted");
        path.set_widget_name("store-path");
        path.set_selectable(true);
        path.set_hexpand(true);
        let copy = gtk::Button::with_label("Copy");
        copy.set_widget_name("copy-store-path");
        copy.set_tooltip_text(Some("Copy this path"));
        let text = path.text();
        copy.connect_clicked(move |button| {
            button.clipboard().set_text(&text);
            button.set_label("Copied");
            let again = button.clone();
            glib::timeout_add_local_once(Duration::from_millis(1500), move || again.set_label("Copy"));
        });
        row.append(&path);
        row.append(&copy);
        settings_view.append(&row);
    }
    // A folder on a drive for what must outlive a restart: /scratch in every sandbox.
    settings_view.append(&label("Scratch folder on a drive", "detail-title"));
    let scratch_note = label(
        "Sandboxed commands get their own folder in it at /scratch, for results and for builds under 1 GiB that must \
         outlive a restart (RAM does not). AssCode keeps its runs/ and logs/ under 50 GiB by removing the oldest first. \
         A folder with a file named KEEP in it stays and does not count. Empty: no /scratch.",
        "muted",
    );
    scratch_note.set_wrap(true);
    settings_view.append(&scratch_note);
    let scratch_row = horizontal(6);
    let scratch_entry = entry("/path/to/a/folder on a drive");
    scratch_entry.set_widget_name("setting-scratch");
    let save_scratch = gtk::Button::with_label("Save folder");
    save_scratch.set_widget_name("save-scratch");
    scratch_row.append(&scratch_entry);
    scratch_row.append(&save_scratch);
    settings_view.append(&scratch_row);
    {
        let (entry, place) = (scratch_entry.clone(), store.clone());
        let reload = move || {
            let current = asscode_store::settings::load(&place).scratch;
            entry.set_text(&current.map(|path| path.display().to_string()).unwrap_or_default());
        };
        reload();
        settings_view.connect_map(move |_| reload());
    }
    {
        let (entry, place, notice) = (scratch_entry.clone(), store.clone(), notice.clone());
        save_scratch.connect_clicked(move |_| {
            let text = entry.text();
            let text = text.trim();
            let result = (|| -> Result<String> {
                let mut current = asscode_store::settings::load(&place);
                current.scratch = if text.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(text);
                    anyhow::ensure!(path.is_absolute() && path.is_dir(), "{text} is not a folder (give its full path)");
                    Some(path)
                };
                asscode_store::settings::save(&place, &current)?;
                Ok(if text.is_empty() {
                    "No scratch folder: sandboxes have no /scratch.".into()
                } else {
                    "Scratch folder saved; it applies from the next command.".into()
                })
            })();
            show_notice(&notice, result);
        });
    }
    // AssCode's own instructions for every model, in ~/.config/asscode/AGENTS.md.
    let instructions_path = asscode_store::settings::global_instructions_path();
    settings_view.append(&label("Instructions for every model", "detail-title"));
    let instructions_note = label(
        "Given to Claude, OpenAI and Ollama alike in every chat and job, before the project's own AGENTS.md and CLAUDE.md. \
         Saved as ~/.config/asscode/AGENTS.md.",
        "muted",
    );
    instructions_note.set_wrap(true);
    settings_view.append(&instructions_note);
    let (instructions_scroll, instructions_view) = editor(false);
    instructions_view.set_widget_name("global-instructions");
    instructions_scroll.set_min_content_height(120);
    instructions_scroll.set_vexpand(true);
    // Read the file whenever Settings is shown, so the box never holds an older copy that Save would write back.
    {
        let view = instructions_view.clone();
        let path = instructions_path.clone();
        let reload = move || {
            if let Some(path) = &path {
                view.buffer().set_text(&std::fs::read_to_string(path).unwrap_or_default());
            }
        };
        reload();
        settings_view.connect_map(move |_| reload());
    }
    settings_view.append(&instructions_scroll);
    let save_instructions = gtk::Button::with_label("Save instructions");
    save_instructions.set_widget_name("save-instructions");
    save_instructions.set_halign(gtk::Align::Start);
    settings_view.append(&save_instructions);
    {
        let notice = notice.clone();
        let view = instructions_view.clone();
        save_instructions.connect_clicked(move |_| {
            let text = edit_text(&view);
            let result = (|| -> Result<String> {
                let path = instructions_path.clone().context("no config folder")?;
                std::fs::create_dir_all(path.parent().context("bad path")?)?;
                let temporary = path.with_extension("md.new");
                std::fs::write(&temporary, text.as_bytes())?;
                std::fs::rename(&temporary, &path)?;
                Ok(if text.trim().is_empty() {
                    "Instructions cleared.".into()
                } else {
                    "Instructions saved; they apply from the next message.".into()
                })
            })();
            show_notice(&notice, result);
        });
    }
    settings_view.append(&crate::context_ui::build(win.clone().upcast(), notice.clone(), store.clone()));
    // Codex runs with AssCode's own Codex home (so its global AGENTS.md stays out); it needs its own sign-in once.
    // Claude: Claude Code's own sign-in (Claude plan); the page may show a code to paste back.
    // Web search: SearXNG, installed separately (it is AGPL-3.0 and not part of AssCode), then the tools are proven.
    settings_view.append(&label("Web search (SearXNG)", "detail-title"));
    let web_state = label("", "muted");
    web_state.set_widget_name("web-search-state");
    web_state.set_wrap(true);
    settings_view.append(&web_state);
    let web_setup = gtk::Button::with_label("Set up web search");
    web_setup.set_widget_name("web-search-setup");
    web_setup.set_halign(gtk::Align::Start);
    web_setup.set_tooltip_text(Some(
        "Installs SearXNG for this user (about 150 MB, no server, no open port) and checks the web tools",
    ));
    settings_view.append(&web_setup);
    let show_web_state: Rc<dyn Fn()> = {
        let web_state = web_state.clone();
        let web_setup = web_setup.clone();
        Rc::new(move || {
            let installed = asscode_mcp::web_helper().is_some();
            web_state.set_text(if installed {
                "SearXNG is installed for AssCode. Models can search the web when the setting above is on."
            } else {
                "Not set up yet. Set up web search installs SearXNG (free, runs only on this machine) for AssCode."
            });
            web_setup.set_label(if installed { "Update web search" } else { "Set up web search" });
        })
    };
    show_web_state();
    {
        let web_state = web_state.clone();
        let show_web_state = Rc::clone(&show_web_state);
        let refresh = refresh.clone();
        web_setup.connect_clicked(move |button| {
            button.set_sensitive(false);
            web_state.set_text("Installing SearXNG… this can take a few minutes.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, String>>();
            thread::spawn(move || {
                let install = std::process::Command::new("/usr/bin/bash")
                    .arg("-c")
                    .arg(include_str!("../../../scripts/install-web-search.sh"))
                    .stdin(std::process::Stdio::null())
                    .output();
                let result = match install {
                    Ok(output) if output.status.success() => {
                        // Prove the web tools with this build before they are offered.
                        let _ = send.send(Ok("Installed. Checking the web tools…".into()));
                        match asscode_providers::asscode_exe().map(|exe| {
                            std::process::Command::new(exe).args(["qualify", "--live-web", "--json"]).output()
                        }) {
                            Some(Ok(checked)) => {
                                let summary: serde_json::Value =
                                    serde_json::from_slice(&checked.stdout).unwrap_or_default();
                                if summary["tools"]["web_search"] == true && summary["tools"]["web_fetch"] == true {
                                    Ok("Web search is set up and checked.".to_owned())
                                } else {
                                    Err(format!(
                                        "SearXNG is installed, but the web tools did not pass AssCode's check: {}",
                                        summary["failed_cases"]
                                    ))
                                }
                            }
                            _ => Err(
                                "SearXNG is installed, but the check could not run (is the asscode command installed?)"
                                    .into(),
                            ),
                        }
                    }
                    Ok(output) => Err(format!(
                        "The installation failed: {}",
                        String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("unknown error")
                    )),
                    Err(error) => Err(format!("The installation could not start: {error}")),
                };
                let _ = send.send(result.map(|text| format!("done:{text}")));
            });
            let (web_state, button, show_web_state, refresh) =
                (web_state.clone(), button.clone(), Rc::clone(&show_web_state), refresh.clone());
            glib::timeout_add_local(Duration::from_millis(300), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(text) if text.starts_with("done:") => {
                            button.set_sensitive(true);
                            show_web_state();
                            web_state.set_text(&format!("{} {}", text.trim_start_matches("done:"), web_state.text()));
                            refresh.emit_clicked();
                            return glib::ControlFlow::Break;
                        }
                        Ok(text) => web_state.set_text(&text),
                        Err(error) => {
                            button.set_sensitive(true);
                            web_state.set_text(&error);
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }

    let sign_ins = label("Claude sign-in", "detail-title");
    settings_view.append(&sign_ins);
    let claude_state = label("Checking…", "muted");
    claude_state.set_widget_name("claude-login-state");
    claude_state.set_wrap(true);
    settings_view.append(&claude_state);
    let claude_row = horizontal(6);
    let claude_login = gtk::Button::with_label("Log in to Claude");
    claude_login.set_widget_name("claude-login");
    claude_login.set_tooltip_text(Some(
        "Sign in to Claude Code with your Claude plan (Pro or Max). An API-key (Console) login is not used.",
    ));
    let claude_link = gtk::LinkButton::with_label("https://claude.ai", "Open the sign-in page");
    claude_link.set_visible(false);
    let claude_code = entry("Paste the code from the sign-in page here");
    claude_code.set_widget_name("claude-login-code");
    claude_code.set_hexpand(true);
    claude_code.set_visible(false);
    let claude_send = gtk::Button::with_label("Send code");
    claude_send.set_visible(false);
    for widget in [
        claude_login.upcast_ref::<gtk::Widget>(),
        claude_link.upcast_ref(),
        claude_code.upcast_ref(),
        claude_send.upcast_ref(),
    ] {
        claude_row.append(widget);
    }
    settings_view.append(&claude_row);
    let check_claude: Rc<dyn Fn()> = {
        let claude_state = claude_state.clone();
        Rc::new(move || {
            let (send, receive) = mpsc::channel();
            thread::spawn(move || {
                let _ = send.send(asscode_providers::claude_login_status());
            });
            let claude_state = claude_state.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || match receive.try_recv() {
                Ok(result) => {
                    claude_state.set_text(&match result {
                        Ok(text) => text,
                        Err(error) => format!("{error:#}. Press Log in to Claude to sign in with your Claude plan."),
                    });
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            });
        })
    };
    let hosted_login = asscode_providers::Config::load().is_ok_and(|config| !config.local_only);
    if hosted_login {
        check_claude();
    } else {
        claude_login.set_sensitive(false);
        claude_state.set_text("Claude login disabled by provider settings.");
    }
    let claude_input: Rc<RefCell<Option<std::process::ChildStdin>>> = Rc::default();
    {
        let claude_input = Rc::clone(&claude_input);
        let code_entry = claude_code.clone();
        let claude_state = claude_state.clone();
        let send_code = move || {
            let claude_code = &code_entry;
            let code = claude_code.text().trim().to_owned();
            if code.is_empty() {
                return;
            }
            if let Some(input) = claude_input.borrow_mut().as_mut() {
                use std::io::Write;
                let written = writeln!(input, "{code}").and_then(|()| input.flush());
                claude_state.set_text(if written.is_ok() {
                    "Code sent; finishing the sign-in…"
                } else {
                    "Could not send the code; start again."
                });
                claude_code.set_text("");
            }
        };
        let sending = send_code.clone();
        claude_send.connect_clicked(move |_| sending());
        claude_code.connect_activate(move |_| send_code());
    }
    {
        let (claude_state, claude_link, claude_code, claude_send) =
            (claude_state.clone(), claude_link.clone(), claude_code.clone(), claude_send.clone());
        let check_claude = Rc::clone(&check_claude);
        let claude_input = Rc::clone(&claude_input);
        let refresh = refresh.clone();
        claude_login.connect_clicked(move |button| {
            let mut child = match asscode_providers::claude_login() {
                Ok(child) => child,
                Err(error) => {
                    claude_state.set_text(&format!("{error:#}"));
                    return;
                }
            };
            *claude_input.borrow_mut() = child.stdin.take();
            button.set_sensitive(false);
            claude_state.set_text("Starting the Claude sign-in… finish it in your browser.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, bool>>();
            for stream in [child.stdout.take().map(|out| Box::new(out) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                let send = send.clone();
                thread::spawn(move || {
                    use std::io::Read;
                    // The code prompt has no line end, so read in chunks rather than lines.
                    let mut reader = stream;
                    let mut seen = String::new();
                    let mut buffer = [0u8; 4096];
                    while let Ok(count) = reader.read(&mut buffer) {
                        if count == 0 {
                            break;
                        }
                        seen.push_str(&String::from_utf8_lossy(&buffer[..count]));
                        if let Some(start) = seen.find("https://") {
                            let link: String = seen[start..].split_whitespace().next().unwrap_or_default().to_owned();
                            if seen[start..].contains(char::is_whitespace) {
                                let _ = send.send(Ok(link));
                                seen.clear();
                            }
                        }
                    }
                });
            }
            thread::spawn(move || {
                let finished = child.wait().is_ok_and(|status| status.success());
                let _ = send.send(Err(finished));
            });
            let (claude_state, claude_link, claude_code, claude_send, button) =
                (claude_state.clone(), claude_link.clone(), claude_code.clone(), claude_send.clone(), button.clone());
            let check_claude = Rc::clone(&check_claude);
            let claude_input = Rc::clone(&claude_input);
            let refresh = refresh.clone();
            glib::timeout_add_local(Duration::from_millis(200), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(link) => {
                            claude_link.set_uri(&link);
                            claude_link.set_visible(true);
                            claude_code.set_visible(true);
                            claude_send.set_visible(true);
                            claude_state.set_text(
                                "Finish signing in with your Claude account in the browser (Open the sign-in page if it did not open). \
                                 If the page shows a code, paste it here and press Send code.",
                            );
                        }
                        Err(finished) => {
                            claude_input.borrow_mut().take();
                            button.set_sensitive(true);
                            claude_link.set_visible(false);
                            claude_code.set_visible(false);
                            claude_send.set_visible(false);
                            if finished {
                                check_claude();
                                refresh.emit_clicked();
                            } else {
                                claude_state.set_text("The Claude sign-in did not finish. Try again.");
                            }
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }

    settings_view.append(&crate::github_ui::sign_in());
    settings_view.append(&label("Codex sign-in for AssCode", "detail-title"));
    let codex_state = label("Checking…", "muted");
    codex_state.set_widget_name("codex-login-state");
    codex_state.set_wrap(true);
    codex_state.set_selectable(true);
    settings_view.append(&codex_state);
    let codex_login = gtk::Button::with_label("Log in to Codex");
    codex_login.set_widget_name("codex-login");
    codex_login.set_halign(gtk::Align::Start);
    settings_view.append(&codex_login);
    let check_codex: Rc<dyn Fn()> = {
        let codex_state = codex_state.clone();
        Rc::new(move || {
            let (send, receive) = mpsc::channel();
            thread::spawn(move || {
                let _ = send.send(asscode_providers::codex_login_status());
            });
            let codex_state = codex_state.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || match receive.try_recv() {
                Ok(result) => {
                    codex_state.set_text(&match result {
                        Ok(text) => text,
                        Err(error) => format!(
                            "{error:#}. AssCode gives Codex its own home folder so your global ~/.codex/AGENTS.md is not mixed in; \
                             sign in once here (your normal Codex login is not touched)."
                        ),
                    });
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            });
        })
    };
    if hosted_login {
        check_codex();
    } else {
        codex_login.set_sensitive(false);
        codex_state.set_text("Codex login disabled by provider settings.");
    }
    {
        let codex_state = codex_state.clone();
        let check_codex = Rc::clone(&check_codex);
        let refresh = refresh.clone();
        codex_login.connect_clicked(move |button| {
            let mut child = match asscode_providers::codex_login() {
                Ok(child) => child,
                Err(error) => {
                    codex_state.set_text(&format!("{error:#}"));
                    return;
                }
            };
            button.set_sensitive(false);
            codex_state.set_text("Starting Codex sign-in… finish it in your browser.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, bool>>();
            for stream in [child.stdout.take().map(|out| Box::new(out) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                let send = send.clone();
                thread::spawn(move || {
                    use std::io::BufRead;
                    for line in std::io::BufReader::new(stream).lines().map_while(|line| line.ok()) {
                        if let Some(start) = line.find("https://") {
                            let link: String = line[start..].split_whitespace().next().unwrap_or_default().to_owned();
                            let _ = send.send(Ok(link));
                        }
                    }
                });
            }
            thread::spawn(move || {
                let finished = child.wait().is_ok_and(|status| status.success());
                let _ = send.send(Err(finished));
            });
            let codex_state = codex_state.clone();
            let check_codex = Rc::clone(&check_codex);
            let refresh = refresh.clone();
            let button = button.clone();
            glib::timeout_add_local(Duration::from_millis(200), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(link) => codex_state.set_text(&format!(
                            "Finish signing in with your ChatGPT account in the browser. If it did not open, open this link: {link}"
                        )),
                        Err(finished) => {
                            button.set_sensitive(true);
                            if finished {
                                // Its safety check runs by itself with the first message or job that uses it.
                                check_codex();
                                refresh.emit_clicked();
                            } else {
                                codex_state.set_text("The Codex sign-in did not finish. Try again.");
                            }
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }

    // A tool call needed a setting that is off: ask the owner (one question at a time).
    {
        let store = store.clone();
        let parent = win.clone();
        let asking = Rc::new(Cell::new(false));
        let show_settings = show_settings.clone();
        let weak = win.downgrade();
        glib::timeout_add_local(Duration::from_millis(700), move || {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            if asking.get() {
                return glib::ControlFlow::Continue;
            }
            let Some(request) = asscode_store::settings::pending(&store).into_iter().next() else {
                return glib::ControlFlow::Continue;
            };
            let web = request.setting == "web";
            let announce = request.setting == "announce";
            // Also dismiss old desktop requests left by an earlier build without changing the saved setting.
            if request.setting != "network" && !web && !announce {
                let _ = asscode_store::settings::answer(&store, &request.id);
                return glib::ControlFlow::Continue;
            }
            asking.set(true);
            let dialog = gtk::AlertDialog::builder()
                .modal(true)
                .message(if web {
                    "A model wants to use the web"
                } else if announce {
                    "A model wants to tell you something"
                } else {
                    "A command needs network access"
                })
                .detail(if web {
                    format!(
                        "A model wants to search the web or read a web page, and web access is switched off:\n\n{}\n\nTurn \
                         web search and pages on for models? The model is waiting for your answer. You can switch it off \
                         again under Settings.",
                        request.reason
                    )
                } else if announce {
                    format!(
                        "A model wants to show you a notification, and maybe say it aloud:\n\n{}\n\nLet models do this from \
                         now on? The model is waiting for your answer. You can switch it off again under Settings.",
                        request.reason
                    )
                } else {
                    format!(
                        "A job's bash command seems to need the internet, and network is switched off:\n\n{}\n\nTurn network on \
                         for bash commands? The job is waiting for your answer. You can switch it off again under Settings.",
                        request.reason
                    )
                })
                .buttons(if web {
                    ["Keep it off", "Turn web on"]
                } else if announce {
                    ["Keep it off", "Allow"]
                } else {
                    ["Keep it off", "Turn network on"]
                })
                .cancel_button(0)
                .default_button(0)
                .build();
            let store = store.clone();
            let asking = Rc::clone(&asking);
            let show_settings = show_settings.clone();
            dialog.choose(Some(&parent), gio::Cancellable::NONE, move |choice| {
                if choice == Ok(1) && asscode_store::settings::is_pending(&store, &request.id) {
                    let mut current = asscode_store::settings::load(&store);
                    if web {
                        current.web = true
                    } else if announce {
                        current.announce = true
                    } else {
                        current.network = true
                    }
                    let _ = asscode_store::settings::save(&store, &current);
                    show_settings();
                }
                let _ = asscode_store::settings::answer(&store, &request.id);
                asking.set(false);
            });
            glib::ControlFlow::Continue
        });
    }

    let away: Rc<RefCell<Vec<asscode_providers::Status>>> = Rc::default();
    // Claude and Codex have to be signed in before anything goes to them.
    let gate = {
        let settings_nav =
            nav.iter().zip(&nav_pages).find(|(_, page)| **page == PAGE_SETTINGS).map(|(item, _)| item.clone());
        let (view, sign_ins) = (settings_view.clone(), sign_ins.clone());
        crate::sign_in::Gate::new(
            win.clone(),
            Rc::new(move || {
                if let Some(nav) = &settings_nav {
                    nav.set_active(true);
                }
                // Once Settings is laid out: scroll to the sign-ins.
                let (view, sign_ins) = (view.clone(), sign_ins.clone());
                glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    if let (Some(scroll), Some(at)) = (
                        view.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>(),
                        sign_ins.compute_point(&view, &gtk::graphene::Point::zero()),
                    ) {
                        scroll.vadjustment().set_value(f64::from(at.y()));
                    }
                });
            }),
        )
    };
    let chat_page = crate::chat_ui::build(
        store.clone(),
        win.clone(),
        Rc::clone(&providers),
        Rc::clone(&away),
        gate.clone(),
        {
            let controls = Rc::clone(&controls);
            Rc::new(move || {
                let path = controls.borrow().view.policy_path.clone();
                (!path.is_empty()).then(|| PathBuf::from(path))
            })
        },
        notice.clone(),
    );
    chat_page.follow.set_active(!layout.borrow().pause_chat_follow);
    settings_view.append(&chat_page.follow);
    settings_view.append(&label("Always jump to the end when the reply finishes.", "muted"));
    {
        let layout = layout.clone();
        let store = store.clone();
        let notice = notice.clone();
        chat_page.follow.connect_toggled(move |button| {
            layout.borrow_mut().pause_chat_follow = !button.is_active();
            if let Err(e) = layout.borrow().save(&store) {
                notice.set_text(&format!("Could not save chat scrolling preference. {e}"));
            }
        });
    }
    if let Some(height) = layout.borrow().chat_input_height {
        chat_page.composer.set(height);
    }
    {
        let (layout, store, notice) = (layout.clone(), store.clone(), notice.clone());
        chat_page.composer.connect_changed(move |height| {
            layout.borrow_mut().chat_input_height =
                Some(height).filter(|height| *height != crate::chat_ui::composer::REST);
            if let Err(e) = layout.borrow().save(&store) {
                notice.set_text(&format!("Could not save the message box size. {e}"));
            }
        });
    }
    stack.add_named(&crate::fit::page(&chat_page.root), Some("chat"));
    crate::questions_ui::watch(store.clone(), win.clone());
    crate::folders_ui::watch_opens(store.clone());
    crate::announce::watch(store.clone());
    let memory_page = crate::memory_ui::build(
        store.clone(),
        {
            let controls = Rc::clone(&controls);
            Rc::new(move || {
                let path = controls.borrow().view.policy_path.clone();
                (!path.is_empty()).then(|| PathBuf::from(path))
            })
        },
        notice.clone(),
    );
    stack.add_named(&crate::fit::page(&memory_page), Some("memory"));
    stack.add_named(&crate::fit::page(&crate::failures_ui::build(store.clone(), notice.clone())), Some("failures"));
    let open_chat = Rc::clone(&chat_page.open);
    {
        let store = store.clone();
        let state = Rc::clone(&controls);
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
        let state = Rc::clone(&controls);
        let notice = notice.clone();
        videos.connect_clicked(move |_| {
            let key = state.borrow().view.selection.clone();
            show_notice(&notice, open_videos(&asscode_core::evidence::videos(&store, &key)));
        });
    }
    {
        let state = Rc::clone(&controls);
        let notice = notice.clone();
        review.connect_clicked(move |_| {
            let page = state.borrow().view.review_page.clone();
            show_notice(&notice, open_in_browser(std::path::Path::new(&page)));
        });
    }
    {
        let store = store.clone();
        let state = Rc::clone(&controls);
        let notice = notice.clone();
        let chat_nav = nav.iter().zip(&nav_pages).find(|(_, page)| **page == PAGE_CHAT).map(|(item, _)| item.clone());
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
    let refresh_chat_providers = Rc::clone(&chat_page.refresh_providers);

    // The name comes from the list above: the items are pictures and have no text of their own.
    for ((item, &page), &name) in nav.iter().zip(&nav_pages).zip(&nav_names) {
        let show_settings = show_settings.clone();
        let page = page as usize;
        let controls = Rc::clone(&controls);
        let send = send.clone();
        let stack = stack.clone();
        let heading = heading.clone();
        let reason = reason.clone();
        item.connect_toggled(move |item| {
            if item.is_active() {
                controls.borrow_mut().page = page as i32;
                heading.set_text(name);
                reason.set_text("");
                stack.set_visible_child_name(match page as i32 {
                    PAGE_SETTINGS => "settings",
                    PAGE_CHAT => "chat",
                    PAGE_MEMORY => "memory",
                    PAGE_FAILURES => "failures",
                    3 => "folders",
                    PAGE_GITHUB => "github",
                    _ => "browser",
                });
                if page as i32 == PAGE_SETTINGS {
                    show_settings();
                }
                let _ = send.send(Request::Navigate(page as i32));
            }
        });
    }
    nav[0].set_active(true);

    let choose = send.clone();
    let selecting = Rc::clone(&controls);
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
    // A click on one of AssCode's notifications: the supervisor left a request; go to that page and open the job or
    // chat it was about, and come to the front.
    {
        let store = store.clone();
        let pages: Vec<(gtk::ToggleButton, i32)> = nav.iter().cloned().zip(nav_pages.iter().copied()).collect();
        let open_chat = Rc::clone(&chat_page.open);
        let select = send.clone();
        let window = win.clone();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if let Some(target) = crate::notify::take_open_request(&store) {
                if let Some((button, _)) = pages.iter().find(|(_, page)| *page == target.page) {
                    button.set_active(true);
                }
                if let Some(key) = target.key {
                    let _ = select.send(Request::Select(key));
                }
                if let Some(chat) = target.chat {
                    open_chat(chat);
                }
                window.present();
            }
            glib::ControlFlow::Continue
        });
    }

    let refresh_request = send.clone();
    refresh.connect_clicked(move |_| {
        let _ = refresh_request.send(Request::Refresh);
    });
    let remember_send = send.clone();
    // The Folders page: it tells the worker to open the policy it manages after every change.
    // Straight to the worker (like the tools checkbox): it is not an operator action that holds up the others.
    let folders_page = crate::folders_ui::build(win.clone().upcast(), notice.clone(), store.clone(), {
        let send = send.clone();
        Rc::new(move |policy: Option<PathBuf>| {
            let _ = send.send(Request::Act(Action::Folders(policy.map(|path| path.to_string_lossy().into_owned()))));
        })
    });
    stack.add_named(&crate::fit::page(&folders_page), Some("folders"));
    // Straight to the worker too: while another action is loading, `dispatch` drops clicks, and a switch must never be
    // ignored. `shown_auto` is what the worker last said, so an older view does not flip the switch back.
    let shown_auto: Rc<Cell<Option<bool>>> = Rc::default();
    {
        let send = send.clone();
        let shown_auto = Rc::clone(&shown_auto);
        auto_switch.connect_active_notify(move |switch| {
            if shown_auto.replace(Some(switch.is_active())) != Some(switch.is_active()) {
                let _ = send.send(Request::Act(Action::AutoAssign(switch.is_active())));
            }
        });
    }
    // What the list offers: the plan with the most left, then every model. The owner's choice stays in the list while
    // its provider is away. Filling the list is not a choice.
    let auto_choices: Rc<RefCell<Vec<ModelChoice>>> = Rc::new(RefCell::new(vec![None]));
    let filling_models = Rc::new(Cell::new(false));
    {
        let send = send.clone();
        let (choices, filling) = (Rc::clone(&auto_choices), Rc::clone(&filling_models));
        model_pick.connect_selected_notify(move |pick| {
            if !filling.get()
                && let Some(choice) = choices.borrow().get(pick.selected() as usize)
            {
                let _ = send.send(Request::Act(Action::AutoModel(choice.clone())));
            }
        });
    }
    let fill_models = {
        let providers = Rc::clone(&providers);
        move |chosen: &ModelChoice| {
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
    };
    for (level, (_, choose, clear)) in folder_rows.iter().enumerate() {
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
    let dispatch = {
        let controls = Rc::clone(&controls);
        let notice = notice.clone();
        move |action| enqueue(&send, &controls, &notice, action)
    };
    {
        let remembering_tools = Rc::clone(&remembering_tools);
        let seen_tools = Rc::clone(&seen_tools);
        use_tools.connect_toggled(move |button| {
            if !remembering_tools.get() {
                seen_tools.set(Some(button.is_active()));
                let _ = remember_send.send(Request::Act(Action::RememberTools(button.is_active())));
            }
        });
    }
    let send_action = dispatch.clone();
    let state = Rc::clone(&controls);
    service.connect_clicked(move |_| {
        let online = state.borrow().view.online;
        send_action(Action::Service(!online));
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
        let state = Rc::clone(&controls);
        button.connect_clicked(move |_| {
            let key = state.borrow().view.selection.clone();
            send_action(Action::TaskDecision { key, decision: decision.into(), reason: reason.text().to_string() })
        });
    }
    let send_action = dispatch.clone();
    let state = Rc::clone(&controls);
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
        let state = Rc::clone(&controls);
        button.connect_clicked(move |_| {
            let key = state.borrow().view.selection.clone();
            send_action(Action::Approval { key, allow: allowed, reason: reason.text().to_string() })
        });
    }
    let send_action = dispatch.clone();
    let state = Rc::clone(&controls);
    let parent = win.clone();
    attach.connect_clicked(move |_| {
        let key = state.borrow().view.selection.clone();
        let send_action = send_action.clone();
        choose_file(&parent, "Trusted gameplay evidence report", &["*.json"], move |path| {
            send_action(Action::Attach { key: key.clone(), path })
        });
    });
    let send_action = dispatch.clone();
    let chosen = Rc::clone(&checkpoint_keys);
    let picker = checkpoint.clone();
    open_checkpoint.connect_clicked(move |_| {
        if let Some(id) = chosen.borrow().get(picker.selected() as usize) {
            send_action(Action::Session(id.clone()));
        }
    });
    let send_action = dispatch.clone();
    let state = Rc::clone(&controls);
    let parent = win.clone();
    capture.connect_clicked(move |_| {
        let key = state.borrow().view.handoff_key.clone();
        let send_action = send_action.clone();
        choose_file(&parent, "OpenCode conversation export", &["*.json"], move |path| {
            send_action(Action::Capture { key: key.clone(), path })
        });
    });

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
            linked
                .set_text("Or start from an existing brief: its text becomes the prompt and the task is linked to it.");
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
    // The GitHub page. A job from an issue goes through New job like any other, with its text filled in.
    let (github_page, github_split) = crate::github_ui::build(
        win.clone().upcast(),
        notice.clone(),
        Rc::new(|| {
            crate::folders::Places::from_env()
                .and_then(|places| crate::folders::list(&places))
                .map(|folders| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default()
        }),
        {
            let (local, title, input) = (local.clone(), title.clone(), input.clone());
            Rc::new(move |name: &str, prompt: &str| {
                local.emit_clicked();
                title.set_text(name);
                input.buffer().set_text(prompt);
            })
        },
    );
    stack.add_named(&crate::fit::page(&github_page), Some("github"));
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
    let state = Rc::clone(&controls);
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
    let submit_input = input.clone();
    let submit_title = title.clone();
    let chosen = Rc::clone(&providers);
    let submit_provider = provider_pick.clone();
    let submit_brief = Rc::clone(&brief_path);
    let submit_notice = notice.clone();
    let submit_tools = use_tools.clone();
    let submit_gate = gate.clone();
    let submit_away = Rc::clone(&away);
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
    win.set_child(Some(&shell));
    // What changes with the size of the tile. The limits grow with the text size.
    {
        let (content, side, summary) = (content.clone(), side.clone(), summary.clone());
        let splits: Vec<_> = github_split.into_iter().chain([work.clone()]).collect();
        let (layout, rail_rings) = (Rc::clone(&layout), side_meters.clone());
        crate::fit::follow(&win, move |width, height| {
            let text = i32::from(layout.borrow().text_size.unwrap_or(crate::text_size::DEFAULT));
            let narrow = width < 700 * text / 100;
            let short = height < 640 * text / 100;
            splits.iter().for_each(|split| split.narrow(narrow));
            margins(&content, if narrow || short { 6 } else { 16 });
            // A short window: the rail closes up before it has to scroll.
            side.set_spacing(if short { 2 } else { 8 });
            side.set_margin_top(if short { 2 } else { 6 });
            side.set_margin_bottom(if short { 2 } else { 6 });
            rail_rings.set_spacing(if short { 2 } else { 6 });
            rail_rings.set_margin_top(if short { 2 } else { 6 });
            summary.set_visible(!short);
        });
    }
    crate::layout::wrap_labels(shell.upcast_ref());

    let widgets = Widgets {
        list,
        scroll,
        detail_title,
        detail_status,
        progress,
        output_view,
        side_meters,
        usage_meters,
        shown_meters: RefCell::default(),
        providers: Rc::clone(&providers),
        service_state,
        service,
        notice,
        heading: summary,
        files,
        sessions,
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
        continue_chat: continue_chat.clone(),
        evidence: evidence.clone(),
        videos: videos.clone(),
        review: review.clone(),
        allow,
        deny,
        local,
        task_json,
        queue_brief,
        submit,
        stack,
        title,
        input,
        capture,
        open_checkpoint,
    };
    widgets.clear();
    let weak = win.downgrade();
    let sent_auto: Cell<Option<bool>> = Cell::new(None);
    let mut starting = false;
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(_win) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        for update in receive.try_iter() {
            starting = update.starting;
            if let Some(busy) = update.busy {
                working.set_visible(busy.any());
                working.set_spinning(busy.any());
                working.set_tooltip_text(busy.any().then(|| busy.describe()).as_deref());
            }
            if let Some(list) = update.providers {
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
                refresh_chat_providers();
                let ready: Vec<String> = providers
                    .borrow()
                    .iter()
                    .filter(|status| status.available)
                    .map(|status| status.label.clone())
                    .collect();
                provider_summary.set_text(&if ready.is_empty() {
                    format!("No provider ready. {}", missing.borrow().join(" · "))
                } else {
                    format!("Providers: {}", ready.join(", "))
                });
            }
            if update.completed_action {
                controls.borrow_mut().loading = false;
            }
            if let Some(message) = update.notice {
                show_notice(&widgets.notice, message);
            }
            if update.close_composer {
                // A queued job is active work: show it in the Work queue.
                if let Some(queue) =
                    nav.iter().zip(&nav_pages).find(|(_, page)| **page == PAGE_QUEUE).map(|(item, _)| item)
                {
                    queue.set_active(true);
                }
                widgets.stack.set_visible_child_name("browser");
                widgets.title.set_text("");
                widgets.input.buffer().set_text("");
            }
            if let Some(view) = update.view
                && controls.borrow().page == update.page
            {
                if *checkpoint_keys.borrow() != view.checkpoints.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>() {
                    *checkpoint_keys.borrow_mut() = view.checkpoints.iter().map(|(id, _)| id.clone()).collect();
                    let labels: Vec<&str> = view.checkpoints.iter().map(|(_, label)| label.as_str()).collect();
                    checkpoint_ids.splice(0, checkpoint_ids.n_items(), &labels);
                }
                widgets.open_checkpoint.set_sensitive(!view.checkpoints.is_empty());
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
                if update.page == 1 {
                    // Changed by the worker (or shown for the first time), not a click on its way there.
                    if sent_auto.replace(Some(view.auto_on)) != Some(view.auto_on)
                        && shown_auto.get() != Some(view.auto_on)
                    {
                        shown_auto.set(Some(view.auto_on));
                        auto_switch.set_active(view.auto_on);
                    }
                    auto_note.set_text(&view.auto_status);
                    fill_models(&view.auto_model);
                    for ((path, _, clear), folder) in folder_rows.iter().zip(&view.priority_folders) {
                        path.set_text(if folder.is_empty() { "No folder chosen" } else { folder });
                        path.set_tooltip_text((!folder.is_empty()).then_some(folder.as_str()));
                        clear.set_visible(!folder.is_empty());
                    }
                }
                widgets.capture.set_sensitive(!view.handoff_key.is_empty());
                widgets.update(&controls, view, starting);
            }
        }
        widgets.service.set_sensitive(!starting && !controls.borrow().loading);
        widgets.submit.set_sensitive(!controls.borrow().loading);
        glib::ControlFlow::Continue
    });
    if let Some(path) = preview {
        let win = win.clone();
        let shell = shell.clone();
        glib::timeout_add_local_once(Duration::from_millis(1100), move || {
            if let Err(error) = capture_view(&win, &shell, &path) {
                eprintln!("Could not capture GTK preview: {error:#}");
                std::process::exit(1);
            }
            win.close();
        });
    }
    let closing = closer;
    win.connect_close_request(move |_| {
        let (done, wait) = mpsc::channel();
        if closing.send(Request::Shutdown(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(3));
        }
        glib::Propagation::Proceed
    });
    win.present();
    Ok(())
}

/// Standard GTK file chooser; calls `chosen` with the absolute path.
fn choose_file(parent: &gtk::ApplicationWindow, title: &str, patterns: &[&str], chosen: impl Fn(String) + 'static) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(title));
    for pattern in patterns {
        filter.add_pattern(pattern);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title(title).modal(true).filters(&filters).build();
    dialog.open(Some(parent), gio::Cancellable::NONE, move |result| {
        if let Ok(file) = result
            && let Some(path) = file.path()
        {
            chosen(path.to_string_lossy().into_owned());
        }
    });
}

fn capture_view(window: &impl IsA<gtk::Native>, shell: &impl IsA<gtk::Widget>, path: &std::path::Path) -> Result<()> {
    let paint = gtk::WidgetPaintable::new(Some(shell));
    let snapshot = gtk::Snapshot::new();
    let (width, height) = (shell.width() as f32, shell.height() as f32);
    paint.snapshot(&snapshot, width.into(), height.into());
    let node = snapshot.to_node().context("GTK has not rendered the preview")?;
    let renderer = window.renderer().context("GTK has no active renderer")?;
    let texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, width, height)));
    texture.save_to_png(path)?;
    println!("GTK preview saved: {} ({width}×{height})", path.display());
    Ok(())
}

struct Widgets {
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    detail_title: gtk::Label,
    detail_status: gtk::Label,
    progress: gtk::ProgressBar,
    output_view: gtk::TextView,
    side_meters: gtk::Box,
    usage_meters: gtk::Box,
    shown_meters: RefCell<Vec<asscode_providers::admission::Meter>>,
    providers: Rc<RefCell<Vec<asscode_providers::Status>>>,
    service_state: gtk::Label,
    service: gtk::Button,
    notice: gtk::Label,
    heading: gtk::Label,
    files: gtk::Box,
    sessions: gtk::Box,
    reason: gtk::Entry,
    attach: gtk::Button,
    merge: gtk::Button,
    discard: gtk::Button,
    approve: gtk::Button,
    revise: gtk::Button,
    steer: gtk::Button,
    archive: gtk::Button,
    retry: gtk::Button,
    cancel: gtk::Button,
    undo: gtk::Button,
    continue_chat: gtk::Button,
    evidence: gtk::Button,
    videos: gtk::Button,
    review: gtk::Button,
    allow: gtk::Button,
    deny: gtk::Button,
    local: gtk::Button,
    task_json: gtk::Button,
    queue_brief: gtk::Button,
    submit: gtk::Button,
    stack: gtk::Stack,
    title: gtk::Entry,
    input: gtk::TextView,
    capture: gtk::Button,
    open_checkpoint: gtk::Button,
}

impl Widgets {
    fn clear(&self) {
        self.visible(0, &View::default());
        self.detail_title.set_text("Task details");
    }

    fn visible(&self, page: i32, view: &View) {
        let queue = is_task_page(page);
        self.scroll.set_visible(page != 3 && page != PAGE_USAGE && page != PAGE_GITHUB);
        self.local.set_visible(queue || page == 1);
        self.task_json.set_visible(page == PAGE_QUEUE);
        self.queue_brief.set_visible(page == 1 && view.selection.starts_with("file:"));
        self.files.set_visible(page == 1 || page == 3 || queue && view.can_attach);
        self.sessions.set_visible(page == 1);
        self.attach.set_visible(queue && view.can_attach);
        self.merge.set_visible(view.branch && view.can_review);
        self.discard.set_visible(view.branch);
        self.approve.set_visible(queue && view.can_review && !view.branch);
        self.revise.set_visible(queue && view.can_review);
        self.steer.set_visible(queue && view.can_steer);
        self.reason.set_placeholder_text(Some(if view.can_steer {
            "Correction for the running job, or reason to cancel"
        } else {
            "Reason for the decision"
        }));
        self.archive.set_visible(queue && view.can_archive);
        self.retry.set_visible(queue && view.can_resume);
        self.cancel.set_visible(queue && view.can_cancel && !view.branch);
        self.undo.set_visible(queue && view.undoable > 0);
        self.continue_chat.set_visible(queue && view.can_continue);
        self.evidence.set_visible(queue && !view.selection.is_empty());
        self.videos.set_visible(queue && view.videos > 0);
        self.review.set_visible((queue || page == 1) && !view.review_page.is_empty());
        if !view.review_page.is_empty() {
            self.review.set_tooltip_text(Some(&format!("Opens {} in your browser", view.review_page)));
        }
        self.allow.set_visible(page == 2 && view.can_decide);
        self.deny.set_visible(page == 2 && view.can_decide);
        self.reason.set_visible(
            (queue && (view.can_review || view.can_archive || view.can_resume || view.can_cancel))
                || page == 2 && view.can_decide,
        );
        self.progress.set_visible(queue && !view.selection.is_empty());
    }

    fn update(&self, controller: &RefCell<Controls>, view: View, starting: bool) {
        let mut control = controller.borrow_mut();
        self.visible(control.page, &view);
        if control.view.rows != view.rows || control.view.selection != view.selection {
            let replace = control.view.rows != view.rows;
            control.render_selection = true;
            drop(control);
            if replace {
                while let Some(child) = self.list.first_child() {
                    self.list.remove(&child);
                }
                for row in &view.rows {
                    self.list.append(&list_item(row));
                }
            }
            let selected = view
                .rows
                .iter()
                .position(|row| row.key == view.selection)
                .and_then(|index| self.list.row_at_index(index as i32));
            self.list.select_row(selected.as_ref());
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
            fill_meters(&self.side_meters, &meters, false);
            fill_meters(&self.usage_meters, &meters, true);
            self.shown_meters.replace(meters);
        }
        self.usage_meters.set_visible(control.page == PAGE_USAGE);
        self.detail_title.set_text(&view.title);
        self.detail_status.set_text(&view.subtitle);
        if control.view.detail != view.detail {
            let buffer = self.output_view.buffer();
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
        self.service.set_icon_name(if view.online {
            "media-playback-stop-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
        self.service.set_tooltip_text(Some(&format!(
            "{} — click to {}",
            state_text,
            if view.online { "stop" } else { "start" }
        )));
        self.service_state.set_text(state_text);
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
        self.heading.set_text(&heading);
        if is_task_page(control.page)
            && let Some(row) = view.rows.iter().find(|row| row.key == view.selection)
        {
            if row.state == "running" || row.state == "starting" {
                self.progress.pulse();
            } else if let Some((done, total)) = row.subtitle.split(' ').next().and_then(|steps| steps.split_once('/')) {
                let done = done.parse::<f64>().unwrap_or_default();
                let total = total.parse::<f64>().unwrap_or(1.0);
                self.progress.set_fraction((done / total.max(1.0)).clamp(0.0, 1.0));
            }
            self.progress.set_text(Some(&row.subtitle));
        }
        control.view = view;
    }
}

/// Colour unified-diff lines in the detail view: additions green, removals red, hunk headers blue.
/// Open a local page in the owner's default browser (whatever is set for web pages, e.g. Brave or Firefox).
pub(crate) fn open_in_browser(page: &std::path::Path) -> Result<String> {
    let uri = gio::File::for_path(page).uri();
    gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
        .context("could not open your web browser")?;
    Ok(format!("Opened {} in your browser.", page.display()))
}

/// Hand videos to the system's default video player (one launch per file).
pub(crate) fn open_videos(videos: &[std::path::PathBuf]) -> Result<String> {
    anyhow::ensure!(!videos.is_empty(), "no videos here");
    for video in videos {
        let uri = gio::File::for_path(video).uri();
        gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            .context("could not open your video player")?;
    }
    Ok(format!("Opened {} video(s) in your video player.", videos.len()))
}

pub(crate) fn colour_diff(buffer: &gtk::TextBuffer) {
    let table = buffer.tag_table();
    for (name, colour) in [("diff-add", "#3fb950"), ("diff-del", "#f85149"), ("diff-hunk", "#58a6ff")] {
        if table.lookup(name).is_none() {
            table.add(&gtk::TextTag::builder().name(name).foreground(colour).build());
        }
    }
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string();
    let mut in_diff = false;
    for (index, line) in text.lines().enumerate() {
        if line.starts_with("── ") || line.starts_with("--- a/") {
            in_diff = true;
        }
        if line.starts_with("Tool calls (") || line.starts_with("Stopped: ") {
            in_diff = false;
        }
        if !in_diff || line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        let tag = if line.starts_with('+') {
            "diff-add"
        } else if line.starts_with('-') {
            "diff-del"
        } else if line.starts_with("@@") {
            "diff-hunk"
        } else {
            continue;
        };
        let Some(start) = buffer.iter_at_line(index as i32) else { continue };
        let mut end = start;
        end.forward_to_line_end();
        buffer.apply_tag_by_name(tag, &start, &end);
    }
}

fn list_item(row: &Row) -> gtk::ListBoxRow {
    let item = gtk::ListBoxRow::new();
    item.set_widget_name(&row.key);
    let info = vertical(3);
    info.append(&label(&row.title, "detail-title"));
    info.append(&label(&format!("{} · {}", row.state, row.subtitle), "muted"));
    item.set_child(Some(&info));
    item
}

#[cfg(test)]
#[path = "ui_test.rs"]
mod tests;
