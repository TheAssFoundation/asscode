use crate::{APP_ID, backend::*, layout::Layout, widgets::*};
use anyhow::{Context, Result};
use gtk::{gio, glib, graphene, prelude::*};
#[cfg(test)]
use rail::fill_meters;
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};
use worker::{Request, worker};

mod compose;
mod handoffs;
mod rail;
mod settings;
mod show;
mod sign_ins;
mod tasks;
mod worker;

struct Controls {
    view: View,
    page: i32,
    loading: bool,
    render_selection: bool,
}

/// Providers as AssCode found them, shared by the pages.
type Statuses = Rc<RefCell<Vec<asscode_providers::Status>>>;

/// What every page needs of the window around it.
#[derive(Clone)]
struct Desk {
    app: gtk::Application,
    win: gtk::ApplicationWindow,
    store: PathBuf,
    layout: Rc<RefCell<Layout>>,
    controls: Rc<RefCell<Controls>>,
    /// To the worker.
    send: Sender<Request>,
    stack: gtk::Stack,
    /// The line at the bottom of the window.
    notice: gtk::Label,
    /// "Refresh this page".
    refresh: gtk::Button,
    /// The providers AssCode found working on this computer; only these are offered.
    providers: Statuses,
    /// Hosted providers that are not ready, most of them for want of a sign-in.
    away: Statuses,
}

impl Desk {
    fn add_page(&self, page: &impl IsA<gtk::Widget>, name: &str) {
        self.stack.add_named(&crate::fit::page(page), Some(name));
    }

    /// Sends the owner's action to the worker, one at a time.
    fn dispatch(&self) -> impl Fn(Action) + Clone + use<> {
        let (send, controls, notice) = (self.send.clone(), Rc::clone(&self.controls), self.notice.clone());
        move |action| enqueue(&send, &controls, &notice, action)
    }

    /// The policy that is open, if any.
    fn policy(&self) -> Rc<dyn Fn() -> Option<PathBuf>> {
        let controls = Rc::clone(&self.controls);
        Rc::new(move || {
            let path = controls.borrow().view.policy_path.clone();
            (!path.is_empty()).then(|| PathBuf::from(path))
        })
    }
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
    let rail = rail::build();
    shell.append(&rail.root);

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

    let desk = Desk {
        app: app.clone(),
        win: win.clone(),
        store: store.clone(),
        layout: Rc::clone(&layout),
        controls,
        send: send.clone(),
        stack,
        notice,
        refresh,
        providers: Rc::default(),
        away: Rc::default(),
    };
    let openers = compose::Openers { local, task_json, queue_brief };
    let handoffs = handoffs::build();
    let tasks = tasks::build(&desk, &handoffs.root);
    let compose = compose::build(&desk);
    let settings = settings::build(&desk);
    let gate = sign_in_gate(&desk, &rail, &settings);
    let chat_page = chat(&desk, &settings, &gate);
    desk.add_page(&crate::memory_ui::build(store.clone(), desk.policy(), desk.notice.clone()), "memory");
    desk.add_page(&crate::failures_ui::build(store.clone(), desk.notice.clone()), "failures");
    tasks.connect(&desk, &rail, Rc::clone(&chat_page.open));

    // The name comes from the list above: the items are pictures and have no text of their own.
    for item in &rail.items {
        let (page, name) = (item.page, item.name);
        let show_settings = Rc::clone(&settings.show);
        let Desk { controls, send, stack, .. } = desk.clone();
        let heading = heading.clone();
        let reason = tasks.reason.clone();
        item.button.connect_toggled(move |item| {
            if item.is_active() {
                controls.borrow_mut().page = page;
                heading.set_text(name);
                reason.set_text("");
                stack.set_visible_child_name(match page {
                    PAGE_SETTINGS => "settings",
                    PAGE_CHAT => "chat",
                    PAGE_MEMORY => "memory",
                    PAGE_FAILURES => "failures",
                    3 => "folders",
                    PAGE_GITHUB => "github",
                    _ => "browser",
                });
                if page == PAGE_SETTINGS {
                    show_settings();
                }
                let _ = send.send(Request::Navigate(page));
            }
        });
    }
    rail.items[0].button.set_active(true);

    open_from_notifications(&desk, &rail, Rc::clone(&chat_page.open));
    let refresh_request = send.clone();
    desk.refresh.connect_clicked(move |_| {
        let _ = refresh_request.send(Request::Refresh);
    });
    // The Folders page: it tells the worker to open the policy it manages after every change.
    // Straight to the worker (like the tools checkbox): it is not an operator action that holds up the others.
    let folders_page = crate::folders_ui::build(win.clone().upcast(), desk.notice.clone(), store.clone(), {
        let send = send.clone();
        Rc::new(move |policy: Option<PathBuf>| {
            let _ = send.send(Request::Act(Action::Folders(policy.map(|path| path.to_string_lossy().into_owned()))));
        })
    });
    desk.add_page(&folders_page, "folders");
    handoffs.connect(&desk);
    let send_action = desk.dispatch();
    let state = Rc::clone(&desk.controls);
    rail.service.connect_clicked(move |_| {
        let online = state.borrow().view.online;
        send_action(Action::Service(!online));
    });
    compose.connect(&desk, &openers, &gate);
    // The GitHub page. A job from an issue goes through New job like any other, with its text filled in.
    let (github_page, github_split) = crate::github_ui::build(
        win.clone().upcast(),
        desk.notice.clone(),
        Rc::new(|| {
            crate::folders::Places::from_env()
                .and_then(|places| crate::folders::list(&places))
                .map(|folders| folders.into_iter().map(|folder| folder.path).collect())
                .unwrap_or_default()
        }),
        {
            let (local, title, input) = (openers.local.clone(), compose.title.clone(), compose.input.clone());
            Rc::new(move |name: &str, prompt: &str| {
                local.emit_clicked();
                title.set_text(name);
                input.buffer().set_text(prompt);
            })
        },
    );
    desk.add_page(&github_page, "github");
    win.set_child(Some(&shell));
    // What changes with the size of the tile. The limits grow with the text size.
    {
        let (content, side, summary) = (content.clone(), rail.fit(), summary.clone());
        let splits: Vec<_> = github_split.into_iter().chain([tasks.work.clone()]).collect();
        let layout = Rc::clone(&layout);
        crate::fit::follow(&win, move |width, height| {
            let text = i32::from(layout.borrow().text_size.unwrap_or(crate::text_size::DEFAULT));
            let narrow = width < 700 * text / 100;
            let short = height < 640 * text / 100;
            splits.iter().for_each(|split| split.narrow(narrow));
            margins(&content, if narrow || short { 6 } else { 16 });
            side(short);
            summary.set_visible(!short);
        });
    }
    crate::layout::wrap_labels(shell.upcast_ref());

    let Desk { controls, stack, notice, providers, away, .. } = desk;
    let widgets = show::Widgets {
        controls,
        stack,
        notice,
        providers,
        away,
        rail,
        working,
        summary,
        openers,
        tasks,
        handoffs,
        compose,
        refresh_chat_providers: chat_page.refresh_providers,
        shown_meters: RefCell::default(),
    };
    widgets.clear();
    let weak = win.downgrade();
    let mut starting = false;
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(_win) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        for update in receive.try_iter() {
            starting = update.starting;
            widgets.receive(update);
        }
        let loading = widgets.controls.borrow().loading;
        widgets.rail.service.set_sensitive(!starting && !loading);
        widgets.compose.submit.set_sensitive(!loading);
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

/// Claude and Codex have to be signed in before anything goes to them; the gate leads to the sign-ins in Settings.
fn sign_in_gate(desk: &Desk, rail: &rail::Rail, settings: &settings::Settings) -> crate::sign_in::Gate {
    let settings_nav = rail.button(PAGE_SETTINGS);
    let (view, sign_ins) = (settings.view.clone(), settings.sign_ins.clone());
    crate::sign_in::Gate::new(
        desk.win.clone(),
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
}

/// The chat page, and what it keeps in the window's layout.
fn chat(desk: &Desk, settings: &settings::Settings, gate: &crate::sign_in::Gate) -> crate::chat_ui::ChatPage {
    let Desk { win, store, layout, notice, providers, away, .. } = desk;
    let chat_page = crate::chat_ui::build(
        store.clone(),
        win.clone(),
        Rc::clone(providers),
        Rc::clone(away),
        gate.clone(),
        desk.policy(),
        notice.clone(),
    );
    chat_page.follow.set_active(!layout.borrow().pause_chat_follow);
    settings.view.append(&chat_page.follow);
    settings.view.append(&label("Always jump to the end when the reply finishes.", "muted"));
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
    desk.add_page(&chat_page.root, "chat");
    crate::questions_ui::watch(store.clone(), win.clone());
    crate::folders_ui::watch_opens(store.clone());
    crate::announce::watch(store.clone());
    chat_page
}

/// A click on one of AssCode's notifications: the supervisor left a request; go to that page and open the job or chat it
/// was about, and come to the front.
fn open_from_notifications(desk: &Desk, rail: &rail::Rail, open_chat: Rc<dyn Fn(String)>) {
    let Desk { win, store, send, .. } = desk;
    let store = store.clone();
    let pages: Vec<(gtk::ToggleButton, i32)> = rail.items.iter().map(|item| (item.button.clone(), item.page)).collect();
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
