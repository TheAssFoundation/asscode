use super::*;
use asscode_core::queue::Queue;
use asscode_store::approvals::Approvals;
use serde_json::json;
use std::{fs, time::Instant};

#[path = "ui_test/chat.rs"]
mod chat;
#[path = "ui_test/folders.rs"]
mod folders;
#[path = "ui_test/notes.rs"]
mod notes;
#[path = "ui_test/operator.rs"]
mod operator;
#[path = "ui_test/settings.rs"]
mod settings;

/// A page of the window is shown directly, past the rail, for tests of the page itself (a hidden page has no size).
/// That the rail opens the pages is checked by every_rail_item_opens_its_page.
fn show_page(root: &gtk::Widget, page: &str) {
    let stack = widget::<gtk::Box>(root, "chat-tabs")
        .ancestor(gtk::Stack::static_type())
        .unwrap()
        .downcast::<gtk::Stack>()
        .unwrap();
    stack.set_visible_child_name(page);
}

fn show_chat_page(root: &gtk::Widget) {
    show_page(root, "chat");
}

fn widget<T: IsA<gtk::Widget> + glib::object::Cast>(root: &gtk::Widget, name: &str) -> T {
    fn find(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
        if root.widget_name() == name {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(current) = child {
            if let Some(found) = find(&current, name) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }
    find(root, name)
        .unwrap_or_else(|| panic!("missing GTK widget {name}"))
        .downcast()
        .unwrap_or_else(|_| panic!("wrong type for GTK widget {name}"))
}

/// Whether a label whose text starts with `start` is anywhere under `root` (code boxes live inside the chat view).
fn has_label_starting(root: &gtk::Widget, start: &str) -> bool {
    if root.clone().downcast::<gtk::Label>().is_ok_and(|label| label.text().starts_with(start)) {
        return true;
    }
    let mut child = root.first_child();
    while let Some(current) = child {
        if has_label_starting(&current, start) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}

#[track_caller]
fn wait_for(condition: impl Fn() -> bool) {
    let context = glib::MainContext::default();
    // Generous: the machine may be busy (a game or a long build running alongside); a pass returns at once anyway.
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        while context.pending() {
            context.iteration(false);
        }
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(12));
    }
    panic!("GTK action did not produce the expected state");
}

#[test]
#[ignore = "requires a GTK display; run locally on Wayland or under Xvfb"]
fn desktop_commits_real_operator_actions() {
    let story = operator::start();
    operator::work_in_progress(&story);
    operator::usage_page(&story);
    operator::queue_a_job(&story);
    operator::correct_a_running_job(&story);
    operator::approvals(&story);
    operator::handoffs(&story);
    settings::switches(&story);
    let (earlier, input) = chat::first_chats(&story);
    settings::web_and_instructions(&story);
    settings::messages(&story);
    settings::shared_context(&story);
    notes::memory(&story);
    notes::failures(&story);
    chat::question(&story, &earlier);
    folders::folders(&story);
    chat::notification(&story, &earlier);
    chat::tool_tree(&story);
    chat::live_answer(&story, &input);
    operator::rail(&story);
}

/// On any page (here Chat, the first page) the side panel learns at once when the supervisor comes online; it used to
/// stay at "starting" until something else refreshed the view.
#[test]
#[ignore = "starts a real supervisor from target/debug/asscode-desktop"]
fn supervisor_state_reaches_the_window_on_every_page() {
    let exe = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("debug/asscode-desktop"))
        .find(|path| path.is_file())
        .expect("cargo build first");
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    fs::create_dir_all(&store).unwrap();
    fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("ASSCODE_DESKTOP_NO_AUTOSTART", "1") };
    let backend = Backend::open(store.clone()).unwrap();
    let (send, requests) = std::sync::mpsc::channel();
    let (updates, receive) = std::sync::mpsc::channel();
    let worker_thread = thread::spawn(move || worker(backend, requests, updates));
    send.send(Request::Navigate(crate::backend::PAGE_CHAT)).unwrap();
    // The page is shown (offline) first; only then does a supervisor come up.
    let shown = Instant::now() + Duration::from_secs(5);
    let mut offline_shown = false;
    while Instant::now() < shown && !offline_shown {
        if let Ok(update) = receive.recv_timeout(Duration::from_millis(200)) {
            offline_shown =
                update.page == crate::backend::PAGE_CHAT && update.view.as_ref().is_some_and(|view| !view.online);
        }
    }
    assert!(offline_shown);
    thread::sleep(Duration::from_millis(1500));
    while receive.try_recv().is_ok() {}
    let mut supervisor = std::process::Command::new(&exe)
        .arg("--supervise")
        .arg(&store)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let mut seen_online = false;
    while Instant::now() < end && !seen_online {
        if let Ok(update) = receive.recv_timeout(Duration::from_millis(200)) {
            seen_online =
                update.page == crate::backend::PAGE_CHAT && update.view.as_ref().is_some_and(|view| view.online);
        }
    }
    asscode_core::supervisor::request_stop(&store).unwrap();
    let _ = supervisor.wait();
    let (done, finished) = std::sync::mpsc::channel();
    let _ = send.send(Request::Shutdown(done));
    let _ = finished.recv_timeout(Duration::from_secs(5));
    let _ = worker_thread.join();
    assert!(seen_online, "the Chat page never heard that the supervisor is online");
}

/// At launch the supervisor comes online while providers are being detected (seconds), so the first report carries
/// both "Starting supervisor…" and "Supervisor online."; the newer one must win, or the window keeps saying
/// "Starting supervisor…" forever.
#[test]
#[ignore = "starts a real supervisor from target/debug/asscode-desktop"]
fn the_last_supervisor_message_is_online() {
    let exe = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("debug/asscode-desktop"))
        .find(|path| path.is_file())
        .expect("cargo build first");
    unsafe { std::env::set_var("ASSCODE_SUPERVISOR_EXE", &exe) };
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    fs::create_dir_all(&store).unwrap();
    fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut backend = Backend::open(store.clone()).unwrap();
    backend.autostart_enabled = true;
    let (send, requests) = std::sync::mpsc::channel();
    let (updates, receive) = std::sync::mpsc::channel();
    let worker_thread = thread::spawn(move || worker(backend, requests, updates));
    let mut last = String::new();
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end && last != "Supervisor online." {
        if let Ok(update) = receive.recv_timeout(Duration::from_millis(200))
            && let Some(Ok(text)) = update.notice
        {
            last = text;
        }
    }
    let (done, finished) = std::sync::mpsc::channel();
    let _ = send.send(Request::Shutdown(done));
    let _ = finished.recv_timeout(Duration::from_secs(10));
    let _ = worker_thread.join();
    for _ in 0..50 {
        if !asscode_core::supervisor::online(&store).unwrap_or(false) {
            break;
        }
        let _ = asscode_core::supervisor::request_stop(&store);
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(last, "Supervisor online.", "the window was left saying {last:?}");
}

#[test]
#[ignore = "requires a GTK display, run this fixture separately"]
fn attachment_and_decision_preview() {
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    unsafe {
        std::env::set_var("ASSCODE_DESKTOP_NO_AUTOSTART", "1");
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config"));
    }
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    assert!(win.titlebar().is_none());
    assert_eq!(win.has_css_class("asscode-workspace"), gtk::check_version(4, 24, 0).is_none());
    let root = win.clone().upcast::<gtk::Widget>();
    widget::<gtk::Button>(&root, "new-chat").emit_clicked();
    drop_draft_files(&root, tmp.path());
    let row = draft_row(&root);
    if std::env::var_os("ASSCODE_TEST_PRIVATE_CLIPBOARD").is_some() {
        let input = widget::<gtk::TextView>(&root, "chat-input");
        let clipboard = input.clipboard();
        let paste = widget::<gtk::Button>(&root, "chat-paste");
        clipboard.set_text("paste test");
        paste.emit_clicked();
        wait_for(|| input.buffer().char_count() == 10);
        input.buffer().set_text("");
        let texture =
            gtk::gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!("../assets/asscode-128.png")))
                .unwrap();
        clipboard.set_texture(&texture);
        input.emit_paste_clipboard();
        wait_for(|| row.observe_children().n_items() == 3);
        let files = gtk::gdk::FileList::from_array(&[gio::File::for_path(tmp.path().join("notes.txt"))]);
        clipboard.set(&files);
        gtk::prelude::WidgetExt::activate_action(&input, "chat.paste", None).unwrap();
        wait_for(|| row.observe_children().n_items() == 4);
        let batch = gtk::gdk::FileList::from_array(&[
            gio::File::for_path(tmp.path().join("notes.txt")),
            gio::File::for_path(tmp.path().join("logo.png")),
        ]);
        clipboard.set(&batch);
        paste.emit_clicked();
        input.emit_paste_clipboard();
        wait_for(|| row.observe_children().n_items() == 8);
        paste.emit_clicked();
        let notice = widget::<gtk::Label>(&root, "notice");
        wait_for(|| notice.text().contains("limit of 8"));
        assert_eq!(row.observe_children().n_items(), 8);
        for _ in 0..6 {
            widget::<gtk::Button>(&root, "chat-remove-attachment").emit_clicked();
        }
        assert_eq!(input.buffer().char_count(), 0);
        // Partial batch and immediate Send. Never submit the remaining files automatically.
        let empty = tmp.path().join("empty.txt");
        fs::write(&empty, []).unwrap();
        input.buffer().set_text("keep typing");
        clipboard.set(&gtk::gdk::FileList::from_array(&[
            gio::File::for_path(&empty),
            gio::File::for_path(tmp.path().join("notes.txt")),
        ]));
        input.emit_paste_clipboard();
        widget::<gtk::Button>(&root, "chat-send").emit_clicked();
        wait_for(|| notice.text().contains("empty.txt") && row.observe_children().n_items() == 3);
        let start = Instant::now();
        wait_for(|| start.elapsed() > Duration::from_millis(120));
        assert!(notice.text().contains("press Send again"));
        assert_eq!(input.buffer().char_count(), 11);
        row.last_child().unwrap().downcast::<gtk::Button>().unwrap().emit_clicked();
        input.buffer().set_text("");
    }
    if let Some(path) = std::env::var_os("ASSCODE_ATTACHMENT_PROOF") {
        let child = win.child().unwrap();
        wait_for(|| capture_view(&win, &child, std::path::Path::new(&path)).is_ok());
    }
    for expected in [1, 0] {
        widget::<gtk::Button>(&root, "chat-remove-attachment").emit_clicked();
        assert_eq!(row.observe_children().n_items(), expected);
    }
    let choices = [
        ("Keep original (Recommended)", "Save the edited picture as a separate file."),
        ("Replace original", "Update the file in place."),
    ]
    .into_iter()
    .map(|(label, description)| asscode_store::questions::Choice {
        label: label.into(),
        description: description.into(),
    })
    .collect();
    let id =
        asscode_store::questions::ask(&store, "Where should I save the edited picture?", choices, false, tmp.path())
            .unwrap();
    let dialog = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.widget_name() == "question-window" && w.is_mapped())
    };
    wait_for(|| dialog().is_some());
    let dialog = dialog().unwrap();
    assert!(dialog.titlebar().is_none());
    assert!(!dialog.has_css_class("asscode-workspace"));
    let body = dialog.child().unwrap();
    widget::<gtk::CheckButton>(&body, "question-option").set_active(true);
    let start = Instant::now();
    wait_for(|| start.elapsed() > Duration::from_millis(180));
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_QUESTION2") {
        wait_for(|| body.width() > 0 && capture_view(&dialog, &body, std::path::Path::new(&path)).is_ok());
    }
    widget::<gtk::Button>(&body, "question-answer").emit_clicked();
    assert_eq!(asscode_store::questions::take_answer(&store, &id).unwrap().chosen, ["Keep original (Recommended)"]);
    win.close();
}

fn draft_row(root: &gtk::Widget) -> gtk::Widget {
    widget::<gtk::Box>(root, "attachment-row").upcast()
}
fn start_drop(root: &gtk::Widget, dir: &std::path::Path) {
    let attach = widget::<gtk::Button>(root, "chat-attach");
    wait_for(|| attach.is_mapped());
    let inner = attach.parent().unwrap().parent().unwrap().parent().unwrap();
    let drop = inner
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|c| c.downcast::<gtk::DropTarget>().ok())
        .unwrap();
    let note = dir.join("notes.txt");
    fs::write(&note, "Compare the colors.").unwrap();
    let logo = dir.join("logo.png");
    fs::write(&logo, include_bytes!("../assets/asscode-128.png")).unwrap();
    let files = gtk::gdk::FileList::from_array(&[gio::File::for_path(note), gio::File::for_path(logo)]);
    let value = glib::BoxedValue(files.to_value());
    assert!(drop.emit_by_name::<bool>("drop", &[&value, &0.0f64, &0.0f64]));
}
fn drop_draft_files(root: &gtk::Widget, dir: &std::path::Path) {
    start_drop(root, dir);
    let row = draft_row(root);
    wait_for(|| row.is_mapped() && row.width() > 0 && row.observe_children().n_items() == 2);
}

#[test]
#[ignore = "requires a GTK display, run this fixture separately"]
fn draft_restart() {
    // GTK's default main context belongs to one thread. The full ignored suite
    // also drives the operator window on a different test thread.
    if std::env::var_os("ASSCODE_DRAFT_FIXTURE_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "ui::tests::draft_restart", "--nocapture"])
            .env("ASSCODE_DRAFT_FIXTURE_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    unsafe {
        std::env::set_var("ASSCODE_DESKTOP_NO_AUTOSTART", "1");
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config"));
    }
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let chat = asscode_core::chat::create(&store, asscode_providers::Provider::Claude, None, None).unwrap();
    asscode_core::chat::save_tabs(&store, std::slice::from_ref(&chat.id)).unwrap();
    let reopen = || {
        open(&app, store.clone(), None).unwrap();
        let win = app.active_window().unwrap();
        let root = win.clone().upcast::<gtk::Widget>();
        let input = widget::<gtk::TextView>(&root, "chat-input").buffer();
        (win, root, input)
    };
    let (win, root, input) = reopen();
    input.set_text("existing conversation");
    widget::<gtk::Button>(&root, "new-chat").emit_clicked();
    assert_eq!(input.char_count(), 0);
    start_drop(&root, tmp.path());
    widget::<gtk::ToggleButton>(&root, "chat-tab").emit_by_name::<()>("clicked", &[]);
    let notice = widget::<gtk::Label>(&root, "notice");
    wait_for(|| notice.text().contains("Pending attachments cancelled"));
    assert_eq!(draft_row(&root).observe_children().n_items(), 0);
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "existing conversation");
    widget::<gtk::Button>(&root, "new-chat").emit_clicked();
    input.set_text("new draft 🌎\nsecond line");
    drop_draft_files(&root, tmp.path());
    win.close();
    fs::remove_file(tmp.path().join("notes.txt")).unwrap();
    fs::remove_file(tmp.path().join("logo.png")).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "draft_process_reader", "--nocapture"])
        .env("ASSCODE_TEST_DRAFT_STORE", &store)
        .status()
        .unwrap();
    assert!(status.success());
    let (win, root, input) = reopen();
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "new draft 🌎\nsecond line");
    assert_eq!(draft_row(&root).observe_children().n_items(), 2);
    for _ in 0..2 {
        widget::<gtk::Button>(&root, "chat-remove-attachment").emit_clicked();
    }
    input.set_text("");
    widget::<gtk::ToggleButton>(&root, "chat-tab").emit_by_name::<()>("clicked", &[]);
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "existing conversation");
    assert_eq!(draft_row(&root).observe_children().n_items(), 0);
    assert!(!store.join("chats/new-draft.json").exists());
    drop_draft_files(&root, tmp.path());
    win.close();
    let (win, root, input) = reopen();
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "existing conversation");
    assert_eq!(draft_row(&root).observe_children().n_items(), 2);
    assert!(asscode_core::chat::messages(&store, &chat.id).is_empty());
    win.close();
}

#[test]
#[ignore = "child of draft_restart"]
fn draft_process_reader() {
    let Some(store) = std::env::var_os("ASSCODE_TEST_DRAFT_STORE") else { return };
    gtk::init().unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    open(&app, store.into(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let input = widget::<gtk::TextView>(&root, "chat-input").buffer();
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "new draft 🌎\nsecond line");
    assert_eq!(draft_row(&root).observe_children().n_items(), 2);
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn evidence_chooser() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("ASSCODE_REVIEW_CHILD").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for (name, body) in [
            ("codex", "echo 'exec fork'"),
            ("claude", "echo '--fork-session'"),
            ("test-worker", "echo \"$4\" >> \"$2/dispatch\""),
        ] {
            let file = dir.join(name);
            fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "ui::tests::evidence_chooser", "--nocapture"])
                .env("ASSCODE_REVIEW_CHILD", "1")
                // Not this computer's plan readings: a plan that is used up disables its button.
                .env("XDG_RUNTIME_DIR", dir)
                .env("ASSCODE_CHAT_WORKER", dir.join("test-worker"))
                .env("ASSCODE_DESKTOP_NO_AUTOSTART", "1")
                .env("PATH", format!("{}:/usr/bin", dir.display()))
                .env("HOME", dir)
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"))
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let mut chat = chat::create(&store, asscode_providers::Provider::OpenAi, Some("test model".into()), None).unwrap();
    chat.session.started = true;
    chat.session.id = Some("fixture".into());
    chat::save(&store, &chat).unwrap();
    let id = &chat.id;
    chat::save_tabs(&store, std::slice::from_ref(id)).unwrap();
    chat::send(&store, id, "Check the launcher footer").unwrap();
    let mut file =
        fs::OpenOptions::new().append(true).open(store.join("chats").join(id).join("messages.jsonl")).unwrap();
    std::io::Write::write_all(
        &mut file,
        b"{\"role\":\"model\",\"turn\":1,\"time\":1,\"text\":\"PASS. Both buttons have equal widths.\"}\n",
    )
    .unwrap();
    let page = asscode_core::evidence::chat_page(&store, id).unwrap();
    let html = fs::read_to_string(page).unwrap();
    let reference = html.split_once("asscode://evidence/").unwrap().1.split('"').next().unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let input = widget::<gtk::TextView>(&root, "chat-input").buffer();
    input.set_text("Keep this draft");
    drop_draft_files(&root, tmp.path());
    let proof = std::env::var_os("ASSCODE_REVIEW_PROOF").map(std::path::PathBuf::from);
    if let Some(dir) = &proof {
        let start = Instant::now();
        wait_for(|| start.elapsed().as_secs() >= 1);
        capture_view(&win, &win.child().unwrap(), &dir.join("chat.png")).unwrap();
    }
    app.lookup_action("review").unwrap().activate(Some(&reference.to_variant()));
    let find = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.title().as_deref() == Some("Next agent") && w.is_mapped())
    };
    wait_for(|| find().is_some());
    let dialog = find().unwrap();
    let child = dialog.child().unwrap();
    assert!(!store.join("dispatch").exists());
    if let Some(dir) = &proof {
        let start = Instant::now();
        wait_for(|| start.elapsed().as_secs() >= 2);
        capture_view(&dialog, &child, &dir.join("chooser.png")).unwrap();
    }
    let same = widget::<gtk::Button>(&child, "review-same");
    assert!(same.is_sensitive());
    same.emit_clicked();
    wait_for(|| store.join("dispatch").exists() && !dialog.is_visible());
    assert_eq!(fs::read_to_string(store.join("dispatch")).unwrap(), "2\n");
    assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "Keep this draft");
    assert_eq!(draft_row(&root).observe_children().n_items(), 2);
    if proof.is_some() {
        let start = Instant::now();
        wait_for(|| start.elapsed().as_secs() >= 1);
    }
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn local_route_preview() {
    if !in_own_process("local_route_preview") {
        return;
    }
    let pictures = tempfile::tempdir().unwrap();
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map_or(pictures.path().to_owned(), PathBuf::from);
    // A pretend Ollama with one model, on this computer only.
    let daemon = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("asscode");
    fs::create_dir_all(&config).unwrap();
    let address = daemon.local_addr().unwrap();
    fs::write(config.join("providers.toml"), format!("local_only = true\nollama_url = \"http://{address}\"\n"))
        .unwrap();
    std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        for mut caller in daemon.incoming().flatten() {
            let lines = std::io::BufReader::new(caller.try_clone().unwrap()).lines().map_while(|line| line.ok());
            let asked: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
            let model = format!("{{\"name\":\"test:4b\",\"model\":\"test:4b\",\"digest\":\"{}\"}}", "a".repeat(64));
            let body = match asked.first().and_then(|line| line.split(' ').nth(1)) {
                Some("/api/version") => "{\"version\":\"fixture\"}".into(),
                Some("/api/status") => "{\"cloud\":{\"disabled\":true}}".into(),
                Some("/api/tags") => format!("{{\"models\":[{model}]}}"),
                _ => "{}".to_owned(),
            };
            let _ = write!(caller, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        }
    });
    assert!(asscode_providers::Config::load().unwrap().local_only);
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.LocalTest"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, tmp.path().join("store"), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    widget::<gtk::ToggleButton>(&root, "nav-8").set_active(true);
    widget::<gtk::Button>(&root, "new-chat").emit_clicked();
    let provider = widget::<gtk::DropDown>(&root, "chat-provider");
    wait_for(|| provider.model().is_some_and(|m| m.n_items() == 2));
    provider.set_selected(1);
    let model = widget::<gtk::DropDown>(&root, "chat-model");
    let note = widget::<gtk::Label>(&root, "chat-route");
    assert_eq!(model.model().unwrap().n_items(), 3);
    for (i, expected) in ["multiple requests", "leave this PC", "one local request"].iter().enumerate() {
        model.set_selected(i as u32);
        wait_for(|| note.is_mapped() && note.text().contains(*expected));
        let start = Instant::now();
        wait_for(|| start.elapsed().as_millis() > 1250);
        capture_view(&win, &win.child().unwrap(), &proof.join(format!("route-{i}.png"))).unwrap();
    }
    assert!(!widget::<gtk::CheckButton>(&root, "chat-tools").is_sensitive());
    widget::<gtk::ToggleButton>(&root, "nav-7").set_active(true);
    let login = widget::<gtk::Button>(&root, "claude-login");
    wait_for(|| login.is_mapped());
    assert!(!login.is_sensitive());
    assert!(!widget::<gtk::Button>(&root, "codex-login").is_sensitive());
    let scroller =
        login.ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let bounds = login.compute_bounds(&scroller).unwrap();
    scroller.vadjustment().set_value(f64::from(bounds.y()) - 140.);
    let start = Instant::now();
    wait_for(|| start.elapsed().as_millis() > 1000);
    capture_view(&win, &win.child().unwrap(), &proof.join("accounts.png")).unwrap();
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn text_size_controls() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("ASSCODE_TEXT_SIZE_CHILD").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "ui::tests::text_size_controls", "--nocapture"])
                .env("ASSCODE_TEXT_SIZE_CHILD", "1")
                .env("ASSCODE_DESKTOP_NO_AUTOSTART", "1")
                .env("HOME", dir)
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"))
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let settings = gtk::Settings::default().unwrap();
    let base = settings.gtk_font_name().map(|f| f.to_string()).unwrap_or_default();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    show_chat_page(&root);
    let proof = std::env::var_os("ASSCODE_TEXT_SIZE_PROOF").map(std::path::PathBuf::from);
    let shoot = |name: &str| {
        if let Some(dir) = &proof {
            let start = Instant::now();
            wait_for(|| start.elapsed().as_millis() >= 800);
            capture_view(&win, &win.child().unwrap(), &dir.join(name)).unwrap();
        }
    };
    let size = || gtk::pango::FontDescription::from_string(&settings.gtk_font_name().unwrap()).size();
    let shown = widget::<gtk::Label>(&root, "text-size");
    assert_eq!(shown.text(), "100 %");
    // The window opens at the desktop's own font: nothing was overridden.
    assert_eq!(settings.gtk_font_name().map(|f| f.to_string()).unwrap_or_default(), base);
    shoot("chat-100.png");
    widget::<gtk::ToggleButton>(&root, &format!("nav-{PAGE_SETTINGS}")).set_active(true);
    show_page(&root, "settings");
    let bigger = widget::<gtk::Button>(&root, "text-bigger");
    wait_for(|| bigger.is_mapped());
    bigger.grab_focus();
    shoot("settings-100.png");
    let start = size();
    for _ in 0..6 {
        bigger.emit_clicked();
    }
    wait_for(|| shown.text() == "160 %");
    assert_eq!(size(), (f64::from(start) * 1.6).round() as i32, "font grew to 160 %");
    assert_eq!(crate::layout::Layout::load(&store).unwrap().text_size, Some(160), "saved for the next start");
    shoot("settings-160.png");
    widget::<gtk::ToggleButton>(&root, &format!("nav-{PAGE_CHAT}")).set_active(true);
    show_page(&root, "chat");
    shoot("chat-160.png");
    widget::<gtk::ToggleButton>(&root, &format!("nav-{PAGE_SETTINGS}")).set_active(true);
    show_page(&root, "settings");
    widget::<gtk::Button>(&root, "text-smaller").emit_clicked();
    wait_for(|| shown.text() == "150 %");
    widget::<gtk::Button>(&root, "text-reset").emit_clicked();
    wait_for(|| shown.text() == "100 %");
    assert_eq!(size(), start, "reset returns to the desktop size");
    assert_eq!(crate::layout::Layout::load(&store).unwrap().text_size, None, "100 % is stored as no override");
    win.close();
}

/// A chat whose answer was cut off by the end of the session is continued by the window a few seconds after it
/// opens; a chat the owner stopped, and a marker left by an older version, are left alone.
#[test]
#[ignore = "isolated GTK display"]
fn cut_off_chat_continues() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("ASSCODE_CONTINUE_CHILD").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Stands in for the turn worker: records which chat and turn it was started for.
        let file = dir.join("test-worker");
        fs::write(&file, "#!/bin/sh\necho \"$3 $4\" >> \"$2/dispatch\"\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "ui::tests::cut_off_chat_continues", "--nocapture"])
                .env("ASSCODE_CONTINUE_CHILD", "1")
                .env("XDG_RUNTIME_DIR", dir)
                .env("ASSCODE_CHAT_WORKER", &file)
                .env("ASSCODE_DESKTOP_NO_AUTOSTART", "1")
                .env("PATH", format!("{}:/usr/bin", dir.display()))
                .env("HOME", dir)
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"))
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    // A process that is gone: its number with a start time no process has.
    let mut gone = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let make = |text: &str, marker: Option<String>| {
        let mut made =
            chat::create(&store, asscode_providers::Provider::OpenAi, Some("test model".into()), None).unwrap();
        made.session.started = true;
        made.session.id = Some("fixture".into());
        chat::save(&store, &made).unwrap();
        chat::send(&store, &made.id, text).unwrap();
        if let Some(marker) = marker {
            fs::write(store.join("chats").join(&made.id).join("running"), marker).unwrap();
        }
        made.id
    };
    let cut = make("Build the terminal package and install it", Some(format!("{pid} 1")));
    // What the model had written of its answer when the session ended.
    let first = store.join("chats").join(&cut).join("turns/1");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("stream.txt"), "The package is built and its 25 tests pass. Next I am instal").unwrap();
    let old = make("Stopped on an older version", Some(pid.to_string()));
    let stopped = make("Stopped by the owner", Some(format!("{pid} 1")));
    chat::stopped(&store, &stopped).unwrap();
    // The cut-off chat was the one on screen when the session ended.
    chat::save_tabs(&store, &[cut.clone(), stopped.clone()]).unwrap();
    chat::save_focus(&store, Some(&cut)).unwrap();
    assert_eq!(chat::interrupted_chats(&store), std::slice::from_ref(&cut));

    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let opened = Instant::now();
    wait_for(|| opened.elapsed().as_secs() >= 3);
    assert!(!store.join("dispatch").exists(), "not before the window has settled");
    let until = Instant::now() + Duration::from_secs(20);
    while !store.join("dispatch").exists() && Instant::now() < until {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(20));
    }
    let settle = Instant::now();
    wait_for(|| settle.elapsed().as_secs() >= 2);
    assert_eq!(fs::read_to_string(store.join("dispatch")).unwrap(), format!("{cut} 2\n"), "one turn, for that chat");
    let notes: Vec<String> = chat::messages(&store, &cut).into_iter().map(|message| message.text).collect();
    assert!(notes.iter().any(|text| text.contains("Continuing by itself (1 of 3)")), "{notes:?}");
    let prompt = fs::read_to_string(store.join("chats").join(&cut).join("turns/2/prompt.txt")).unwrap();
    assert!(prompt.contains("was cut off") && prompt.contains("Build the terminal package"), "{prompt}");
    assert!(prompt.contains("Next I am instal"), "the model gets what it had written: {prompt}");
    let kept = chat::messages(&store, &cut).into_iter().find(|message| message.role == "cut").expect("kept");
    assert!(kept.text.starts_with("The package is built") && kept.text.contains("[cut off here"), "{}", kept.text);
    for id in [&old, &stopped] {
        assert_eq!(chat::turns(&store, id).len(), 1, "left alone");
    }
    if let Some(dir) = std::env::var_os("ASSCODE_CONTINUE_PROOF").map(std::path::PathBuf::from) {
        capture_view(&win, &win.child().unwrap(), &dir.join("continued.png")).unwrap();
    }
    win.close();
}

/// Run the window test `name` in a process and home of its own; true inside that process.
fn in_own_process(name: &str) -> bool {
    if std::env::var_os("ASSCODE_OWN_PROCESS").is_some() {
        return true;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", &format!("ui::tests::{name}"), "--nocapture"])
        .env("ASSCODE_OWN_PROCESS", "1")
        .env("ASSCODE_NO_CONTINUE", "1")
        .env("ASSCODE_DESKTOP_NO_AUTOSTART", "1")
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .status()
        .unwrap();
    assert!(status.success());
    false
}

fn answer(turn: u32, piece: u32) -> String {
    format!(
        "## Step {turn}.{piece}\nThe **build** ran and `cargo` was happy, so the next part could start. {}\n\n\
             ```sh\ncargo test --locked # {turn}.{piece}\n```\n",
        "Some more words about what was found and why it matters. ".repeat(8)
    )
}

/// A chat of 40 answers with 60 tool calls each and 240 MB of replaced pictures; its folder.
fn long_chat(store: &std::path::Path) -> (asscode_core::chat::Chat, PathBuf) {
    use asscode_core::chat;
    let made = chat::create(store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
    let folder = store.join("chats").join(&made.id);
    let mut log = String::new();
    let line = |role: &str, text: String, turn: Option<u32>| {
        let message = chat::Message { role: role.into(), text, time: 1_797_070_003, turn };
        serde_json::to_string(&message).unwrap() + "\n"
    };
    for turn in 1..=40u32 {
        let dir = folder.join("turns").join(turn.to_string());
        fs::create_dir_all(dir.join("undo")).unwrap();
        let (mut stream, mut tools) = (String::new(), String::new());
        for call in 0..60 {
            if call % 10 == 0 {
                stream.push_str(&format!("{}\n", answer(turn, call / 10)));
            }
            stream.push_str(&format!("[tool: bash {{\"command\":\"make part-{turn}-{call}\"}}]\n"));
            let entry = json!({"tool":"bash","args":{"command":format!("make part-{turn}-{call}")},"verdict":"ok",
                "detail":format!("exit status 0\n{}", "one line of output\n".repeat(20))});
            tools.push_str(&format!("{entry}\n"));
        }
        stream.push_str(&format!("The end of answer {turn}."));
        fs::write(dir.join("stream.txt"), stream).unwrap();
        fs::write(dir.join("tools.jsonl"), tools).unwrap();
        log += &line("you", format!("Question number {turn}, please look at it"), None);
        log += &line("model", format!("The end of answer {turn}."), Some(turn));
    }
    // Pictures the model replaced: 60 copies of 2 MB before and after.
    let undo = folder.join("turns/20/undo");
    let picture: Vec<u8> = (0..2_000_000u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    for n in 0..60 {
        asscode_mcp::changes::record(
            &undo,
            std::path::Path::new(&format!("shot-{n}.png")),
            Some((&picture, 0o644)),
            &picture,
        )
        .unwrap();
    }
    fs::write(folder.join("messages.jsonl"), log).unwrap();
    (made, folder)
}

/// A long chat must cost next to nothing while nobody types: it once read every saved file copy of the chat (1.3 GB)
/// three times a second and drew at the display's full rate. Prints what it measured; the limits are generous.
#[test]
#[ignore = "isolated GTK display"]
fn long_chat_stays_cheap() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("long_chat_stays_cheap") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let (made, folder) = long_chat(&store);
    chat::save_tabs(&store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(&store, Some(&made.id)).unwrap();

    let started = Instant::now();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let view = widget::<gtk::TextView>(&root, "chat-view");
    let text = || {
        let buffer = view.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    wait_for(|| text().contains("The end of answer 40."));
    let shown = started.elapsed();
    let settle = |seconds: f32| {
        let since = Instant::now();
        while since.elapsed().as_secs_f32() < seconds {
            if !glib::MainContext::default().iteration(false) {
                thread::sleep(Duration::from_millis(2));
            }
        }
    };
    let used = || {
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let ticks: Vec<u64> =
            stat.rsplit(')').next().unwrap().split_whitespace().skip(11).take(2).map(|n| n.parse().unwrap()).collect();
        let io = fs::read_to_string("/proc/self/io").unwrap();
        let read: u64 = io.lines().next().unwrap().trim_start_matches("rchar: ").parse().unwrap();
        (ticks.iter().sum::<u64>() as f64 / 100., read)
    };
    let measure = |name: &str, during: &dyn Fn(u32)| {
        let clock = win.frame_clock().unwrap();
        let (frames, before) = (clock.frame_counter(), used());
        for second in 0..5 {
            during(second);
            settle(1.);
        }
        let after = used();
        let (cpu, read) = ((after.0 - before.0) * 20., (after.1 - before.1) as f64 / 5e6);
        let frames = (clock.frame_counter() - frames) / 5;
        println!("MEASURED {name}: {cpu:.0} % of one core, {read:.1} MB/s read, {frames} frames/s");
        (cpu, read, frames)
    };
    println!("MEASURED open: {} ms", shown.as_millis());
    settle(4.);
    let idle = measure("idle", &|_| {});
    // The next answer is being written: a line of text and a call each second.
    fs::create_dir_all(folder.join("turns/41")).unwrap();
    fs::write(folder.join("running"), std::process::id().to_string()).unwrap();
    let live = measure("answering", &|second| {
        let stream: String = (0..=second)
            .map(|n| format!("{}\n[tool: bash {{\"command\":\"make live-{n}\"}}]\n", answer(41, n)))
            .collect();
        fs::write(folder.join("turns/41/stream.txt"), stream).unwrap();
    });
    if std::env::var_os("ASSCODE_LONG_MEASURE_ONLY").is_none() {
        assert!(idle.0 < 10. && idle.1 < 5. && idle.2 < 10, "an idle long chat is busy: {idle:?}");
        assert!(live.0 < 40. && live.1 < 20., "an answer in a long chat is slow: {live:?}");
    }
    win.close();
}

/// Scrolled up, the reader is left there while the answer goes on, and one press goes back to the end and follows it
/// again; messages that are not laid out come with a press at the top, without moving what is being read.
#[test]
#[ignore = "isolated GTK display"]
fn skip_to_end() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("skip_to_end") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let (made, folder) = long_chat(&store);
    chat::save_tabs(&store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(&store, Some(&made.id)).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let view = widget::<gtk::TextView>(&root, "chat-view");
    let (skip, earlier) = (widget::<gtk::Button>(&root, "chat-skip"), widget::<gtk::Button>(&root, "chat-earlier"));
    let text = || {
        let buffer = view.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    let place = view.vadjustment().unwrap();
    let at_end = || place.upper() > place.page_size() * 2. && place.upper() - place.page_size() - place.value() < 2.;
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from);
    let shoot = |name: &str| {
        if let Some(dir) = &proof {
            settle(300);
            wait_for(|| capture_view(&win, &win.child().unwrap(), &dir.join(name)).is_ok());
        }
    };
    let wheel = view
        .parent()
        .unwrap()
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|o| o.downcast::<gtk::EventControllerScroll>().ok())
        .find(|c| c.propagation_phase() == gtk::PropagationPhase::Capture)
        .unwrap();
    let by_hand = |value: f64| {
        wheel.emit_by_name::<bool>("scroll", &[&0f64, &-1f64]);
        place.set_value(value);
    };
    // A chat opens at its newest message, and only the newest part of a long one is laid out.
    wait_for(|| text().contains("The end of answer 40.") && at_end());
    assert!(!text().contains("Question number 1,") && !skip.is_visible() && !earlier.is_visible());
    // Code boxes have the view's width.
    let wanted = view.width() - view.left_margin() - view.right_margin() - 28;
    let code = widget::<gtk::Button>(&root, "chat-copy-code").parent().unwrap().parent().unwrap();
    wait_for(|| code.width_request() == wanted);

    // While an answer is written.
    let live = folder.join("turns/41");
    fs::create_dir_all(&live).unwrap();
    fs::write(folder.join("running"), std::process::id().to_string()).unwrap();
    let write = |pieces: u32| {
        fs::write(live.join("stream.txt"), (0..pieces).map(|n| answer(41, n)).collect::<String>()).unwrap();
    };
    write(2);
    wait_for(|| text().contains("Step 41.1") && at_end());
    settle(400);
    assert!(!skip.is_visible(), "nothing to skip at the end");
    shoot("at-end.png");
    let middle = (place.upper() / 2.).round();
    by_hand(middle);
    wait_for(|| skip.is_visible());
    write(4);
    wait_for(|| text().contains("Step 41.3"));
    settle(600);
    assert!((place.value() - middle).abs() < 2., "left where it was read: {} {middle}", place.value());
    shoot("scrolled-up.png");
    skip.emit_clicked();
    wait_for(|| at_end() && !skip.is_visible());
    shoot("skipped.png");
    // The same once more for a clip: read further up while text arrives, then skip.
    if let Some(dir) = std::env::var_os("ASSCODE_LONG_FRAMES").map(PathBuf::from) {
        let (began, frame) = (Instant::now(), std::cell::Cell::new(0u32));
        let film = |ms: u128| {
            let since = Instant::now();
            while since.elapsed().as_millis() < ms {
                settle(20);
                if began.elapsed().as_millis() >= u128::from(frame.get()) * 100
                    && capture_view(&win, &win.child().unwrap(), &dir.join(format!("{:04}.png", frame.get()))).is_ok()
                {
                    frame.set(frame.get() + 1);
                }
            }
        };
        let grow = |from: usize, to: usize| {
            let whole: String = (0..6).map(|n| answer(41, n)).collect();
            for part in from..to {
                let end = whole.len() * part / 40;
                fs::write(live.join("stream.txt"), whole.get(..end).unwrap_or(&whole)).unwrap();
                film(250);
            }
        };
        grow(26, 32);
        for step in 1..=12 {
            by_hand(place.upper() - place.page_size() - f64::from(step) * 60.);
            film(100);
        }
        grow(32, 38);
        film(500);
        skip.emit_clicked();
        grow(38, 41);
        film(1200);
        assert!(at_end());
    }
    write(7);
    wait_for(|| text().contains("Step 41.6") && at_end());
    settle(600);
    assert!(at_end() && !skip.is_visible(), "the end is followed again");

    // The part that is not laid out.
    by_hand(0.);
    wait_for(|| earlier.is_visible() && skip.is_visible());
    shoot("top.png");
    let first = text().lines().find(|line| line.contains("Question number")).unwrap().to_owned();
    let top = || {
        let (_, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, 10, 30);
        let (mut from, _) = view.line_at_y(y);
        let mut to = from;
        to.forward_to_line_end();
        from.set_line_offset(0);
        view.buffer().text(&from, &to, false).to_string()
    };
    let reading = top();
    earlier.emit_clicked();
    wait_for(|| {
        !text().trim_start().contains(&format!("You\n{first}")) || !text().starts_with(&format!("You\n{first}"))
    });
    settle(700);
    assert_eq!(top(), reading, "what was being read stays in place");
    shoot("earlier.png");
    for _ in 0..40 {
        if text().contains("Question number 1,") {
            break;
        }
        by_hand(0.);
        wait_for(|| earlier.is_visible());
        let before = text().len();
        earlier.emit_clicked();
        wait_for(|| text().len() > before);
        settle(300);
    }
    assert!(text().contains("Question number 1,") && text().contains("Step 41.6"), "the whole chat can be read");
    by_hand(0.);
    settle(300);
    assert!(!earlier.is_visible());
    skip.emit_clicked();
    wait_for(|| at_end() && !skip.is_visible());
    win.close();
}

/// The status words by Send stand inside a bar that moves while this chat is working and is not drawn when it is not
/// (owner, 29 December 2026).
#[test]
#[ignore = "isolated GTK display"]
fn status_bar() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("status_bar") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let (made, folder) = long_chat(&store);
    chat::save_tabs(&store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(&store, Some(&made.id)).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    show_chat_page(&root);
    let hint = widget::<gtk::Label>(&root, "chat-hint");
    let bar = widget::<gtk::Spinner>(&root, "chat-working");
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from);
    let shoot = |name: &str| {
        if let Some(dir) = &proof {
            wait_for(|| capture_view(&win, &win.child().unwrap(), &dir.join(name)).is_ok());
        }
    };
    let around = || bar.is_spinning() && bar.is_visible() && hint.is_mapped();
    wait_for(|| hint.text().starts_with("Ctrl+Enter sends.") && hint.is_mapped());
    settle(600);
    assert!(!bar.is_spinning() && !bar.is_visible(), "idle: no spinner");
    assert!(!hint.text().contains("Stop ends it"));
    shoot("status-idle.png");
    // This chat starts to answer.
    fs::create_dir_all(folder.join("turns/41")).unwrap();
    fs::write(folder.join("turns/41/stream.txt"), "Working on it.").unwrap();
    fs::write(folder.join("running"), std::process::id().to_string()).unwrap();
    wait_for(|| hint.text().contains("Answering… (Stop ends it)") && bar.is_spinning());
    settle(300);
    shoot("status-busy-first.png");
    assert!(around(), "the spinner shows while the chat answers");
    let mut pictures = Vec::new();
    for n in 0..12 {
        settle(150);
        shoot(&format!("status-busy-{n:02}.png"));
        if let Some(dir) = &proof {
            pictures.push(fs::read(dir.join(format!("status-busy-{n:02}.png"))).unwrap());
        }
    }
    if proof.is_some() {
        pictures.dedup();
        assert!(pictures.len() >= 6, "the bar moves: {} different pictures of 12", pictures.len());
    }
    // The answer is there.
    fs::remove_file(folder.join("running")).unwrap();
    wait_for(|| !bar.is_spinning() && !hint.text().contains("Stop ends it"));
    settle(300);
    shoot("status-done.png");
    win.close();
}

/// Choosing Claude brings the crab: he snaps his claws three times, slowly enough to see, and ends with open claws. Any
/// other choice sends him away, and a list that is only filled in again leaves him in peace.
#[test]
#[ignore = "isolated GTK display"]
fn claude_brings_the_crab() {
    gtk::init().unwrap();
    gtk::Settings::default().unwrap().set_gtk_enable_animations(true);
    let names = gtk::StringList::new(&["Choose", "Claude", "Codex"]);
    let pick = gtk::DropDown::builder().model(&names).build();
    let crab = crate::crab::beside(&pick, |index| index == 1);
    let row = crate::fit::row(7);
    row.append(&pick);
    row.append(&crab);
    let win = gtk::ApplicationWindow::builder().child(&row).default_width(400).build();
    win.present();
    wait_for(|| pick.is_mapped());
    assert!(!crab.is_visible());
    // Every change of the claws with its time, until they have been still for a second.
    let watch = || {
        let (start, last) = (Instant::now(), std::cell::Cell::new(Instant::now()));
        let (seen, shut) = (RefCell::new(Vec::new()), std::cell::Cell::new(false));
        wait_for(|| {
            if crab.has_css_class("shut") != shut.get() {
                shut.set(!shut.get());
                last.set(Instant::now());
                seen.borrow_mut().push(start.elapsed().as_millis());
            }
            last.get().elapsed().as_millis() > 1000
        });
        seen.into_inner()
    };
    pick.set_selected(1);
    let seen = watch();
    assert!(crab.is_mapped() && !crab.has_css_class("shut"), "he stays, with open claws");
    assert_eq!(seen.len(), 6, "three snaps: {seen:?}");
    assert!(seen.windows(2).all(|pair| pair[1] - pair[0] >= 150), "slow enough to see: {seen:?}");
    if let Some(dir) = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from) {
        wait_for(|| capture_view(&win, &row, &dir.join("crab.png")).is_ok());
    }
    // The list is filled in again, as Refresh does.
    names.splice(0, 3, &["Choose", "Claude", "Codex"]);
    pick.set_selected(1);
    assert!(watch().is_empty() && crab.is_visible());
    pick.set_selected(2);
    wait_for(|| !crab.is_visible());
    pick.set_selected(1);
    assert_eq!(watch().len(), 6, "chosen again, he snaps again");
    // A desktop with animations switched off: he is there and holds still.
    pick.set_selected(0);
    wait_for(|| !crab.is_visible());
    gtk::Settings::default().unwrap().set_gtk_enable_animations(false);
    pick.set_selected(1);
    assert!(watch().is_empty() && crab.is_visible());
    win.close();
}

/// Decisions asked together: one window with all of them, nothing sent while one is open, every answer handed over at
/// once; a window that is closed comes back; one question alone looks as before.
#[test]
#[ignore = "isolated GTK display"]
fn decisions_together() {
    use asscode_store::questions::{self, Ask, Choice};
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("decisions_together") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, store.clone(), None).unwrap();
    let main = app.active_window().unwrap();
    let ask = |question: &str, multiple: bool, options: &[(&str, &str)]| Ask {
        question: question.into(),
        multiple,
        options: options
            .iter()
            .map(|(label, description)| Choice { label: (*label).into(), description: (*description).into() })
            .collect(),
    };
    let ids = questions::ask_all(
        &store,
        vec![
            ask(
                "When a model says \"finished\" but the backlog still has open items, what should happen?",
                false,
                &[
                    ("Send it back, at most 3 times (Recommended)", "It continues by itself, then asks you."),
                    ("Only warn me", "The answer is marked and nothing continues by itself."),
                ],
            ),
            ask("What may helper models do?", false, &[("Read only (Recommended)", "They report back."), ("Edit", "")]),
            ask("Which platforms should be tested?", true, &[("Linux desktop", ""), ("Steam Deck", ""), ("VM", "")]),
            ask(
                "Which browser should be used?",
                false,
                &[("Its own (Recommended)", "None of your logins."), ("Mine", "")],
            ),
        ],
        tmp.path(),
    )
    .unwrap();
    let windows = || -> Vec<gtk::Window> {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .filter(|window| window.widget_name() == "question-window" && window.is_mapped())
            .collect()
    };
    fn all<T: IsA<gtk::Widget>>(root: &gtk::Widget, name: &str, found: &mut Vec<T>) {
        if root.widget_name() == name {
            found.push(root.clone().downcast::<T>().unwrap());
        }
        let mut child = root.first_child();
        while let Some(current) = child {
            all(&current, name, found);
            child = current.next_sibling();
        }
    }
    let shoot = |window: &gtk::Window, name: &str| {
        if let Some(dir) = std::env::var_os("ASSCODE_DECISIONS_PROOF").map(PathBuf::from) {
            let since = Instant::now();
            wait_for(|| since.elapsed() > Duration::from_millis(300));
            wait_for(|| capture_view(window, &window.child().unwrap(), &dir.join(name)).is_ok());
        }
    };
    wait_for(|| windows().len() == 1);
    // Closing it answers nothing; the same window comes back.
    windows()[0].close();
    wait_for(|| windows().is_empty());
    assert_eq!(questions::pending(&store).len(), 4);
    wait_for(|| windows().len() == 1);
    let window = windows().remove(0);
    let root = window.clone().upcast::<gtk::Widget>();
    let (mut options, mut texts, mut skips) = (Vec::new(), Vec::new(), Vec::new());
    all::<gtk::CheckButton>(&root, "question-option", &mut options);
    all::<gtk::Entry>(&root, "question-text", &mut texts);
    all::<gtk::CheckButton>(&root, "question-skip-one", &mut skips);
    assert_eq!((options.len(), texts.len(), skips.len()), (9, 4, 4));
    let (send, note) = (widget::<gtk::Button>(&root, "question-answer"), widget::<gtk::Label>(&root, "question-note"));
    let place = widget::<gtk::ScrolledWindow>(&root, "question-scroll").vadjustment();
    // Laid out a moment after it is mapped.
    wait_for(|| window.height() > 0 && place.page_size() > 0.);
    eprintln!("SIZE window {} list {} of {}", window.height(), place.page_size(), place.upper());
    assert!(window.height() <= 820, "fits a small screen: {}", window.height());
    assert!(place.upper() > place.page_size(), "this many questions scroll");
    shoot(&window, "all.png");
    // The groups are independent: a choice in one question leaves the others alone.
    options[0].set_active(true);
    options[2].set_active(true);
    assert!(options[0].is_active() && options[2].is_active());
    options[4].set_active(true);
    options[6].set_active(true);
    send.emit_clicked();
    assert!(note.text().starts_with("Question 4 has no answer yet"), "{}", note.text());
    assert_eq!(questions::pending(&store).len(), 4, "nothing is sent until every question is answered or skipped");
    wait_for(|| place.value() > 0.);
    shoot(&window, "one-open.png");
    skips[1].set_active(true);
    assert!(!options[2].is_sensitive() && !texts[1].is_sensitive() && options[0].is_sensitive());
    texts[3].set_text("Firefox, own profile");
    send.emit_clicked();
    wait_for(|| windows().is_empty());
    let answers: Vec<_> = ids.iter().map(|id| questions::take_answer(&store, id).unwrap()).collect();
    assert_eq!(answers[0].chosen, ["Send it back, at most 3 times (Recommended)"]);
    assert!(answers[1].skipped && answers[1].chosen.is_empty());
    assert_eq!(answers[2].chosen, ["Linux desktop", "VM"]);
    assert_eq!(answers[3].text, "Firefox, own profile");

    // Skip all, and a call the model gave up on.
    let two = || vec![ask("A?", false, &[("1", ""), ("2", "")]), ask("B?", false, &[("1", ""), ("2", "")])];
    let ids = questions::ask_all(&store, two(), tmp.path()).unwrap();
    wait_for(|| windows().len() == 1);
    widget::<gtk::Button>(windows()[0].upcast_ref(), "question-skip").emit_clicked();
    wait_for(|| windows().is_empty());
    assert!(ids.iter().all(|id| questions::take_answer(&store, id).unwrap().skipped));
    let ids = questions::ask_all(&store, two(), tmp.path()).unwrap();
    wait_for(|| windows().len() == 1);
    for id in &ids {
        questions::withdraw(&store, id);
    }
    wait_for(|| windows().is_empty());

    // One question alone: no numbers, no scrolling, no per-question skip.
    let id = questions::ask(&store, "Save as a copy?", two().remove(0).options, false, tmp.path()).unwrap();
    wait_for(|| windows().len() == 1);
    let window = windows().remove(0);
    let root = window.clone().upcast::<gtk::Widget>();
    let mut skips = Vec::new();
    all::<gtk::CheckButton>(&root, "question-skip-one", &mut skips);
    assert!(skips.is_empty());
    assert_eq!(widget::<gtk::Button>(&root, "question-answer").label().unwrap(), "Answer");
    shoot(&window, "alone.png");
    widget::<gtk::CheckButton>(&root, "question-option").set_active(true);
    widget::<gtk::Button>(&root, "question-answer").emit_clicked();
    wait_for(|| windows().is_empty());
    assert_eq!(questions::take_answer(&store, &id).unwrap().chosen, ["1"]);
    main.close();
}

/// Prints every widget whose smallest possible width is at least 200 px, with its name and classes (diagnostic for
/// the narrowing test): the widgets that hold the window wide.
fn print_wide(root: &gtk::Widget, depth: usize) {
    let min = root.measure(gtk::Orientation::Horizontal, -1).0;
    if min < 200 {
        return;
    }
    println!(
        "WIDE {min:>5} px {}{} name={:?} classes={:?}",
        "  ".repeat(depth),
        root.type_().name(),
        root.widget_name(),
        root.css_classes()
    );
    let mut child = root.first_child();
    while let Some(widget) = child {
        print_wide(&widget, depth + 1);
        child = widget.next_sibling();
    }
}

/// First widget with this CSS class, searching the children below `root` (code blocks sit inside the message text).
fn find_class(root: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if root.has_css_class(class) {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = find_class(&widget, class) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

/// A code block in a chat must not hold the window wide: the owner could not tile the window narrower (30 December
/// 2026, "the rigid chat boxes"). The window's smallest possible width is measured after the layout has settled.
#[test]
#[ignore = "isolated GTK display"]
fn code_block_lets_the_window_narrow() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("code_block_lets_the_window_narrow") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let made = chat::create(&store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
    let folder = store.join("chats").join(&made.id);
    let code =
        "```bash\nmake part-one-with-a-long-name --flag-one --flag-two --flag-three --flag-four --flag-five\n```";
    let you = chat::Message { role: "you".into(), text: "Show me the command".into(), time: 1_797_070_003, turn: None };
    let model = chat::Message {
        role: "model".into(),
        text: format!("Run this:\n\n{code}\n\nDone."),
        time: 1_797_070_004,
        turn: Some(1),
    };
    let log: String = [you, model].iter().map(|m| serde_json::to_string(m).unwrap() + "\n").collect();
    fs::write(folder.join("messages.jsonl"), log).unwrap();
    chat::save_tabs(&store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(&store, Some(&made.id)).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    show_chat_page(&root);
    wait_for(|| find_class(&root, "code-block").is_some_and(|block| block.is_mapped()));
    let since = Instant::now();
    wait_for(|| since.elapsed().as_millis() >= 1500);
    let (narrowest, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
    let block = find_class(&root, "code-block").unwrap();
    println!("CODE BOX {} px (minimum {} px)", block.width(), block.measure(gtk::Orientation::Horizontal, -1).0);
    print_wide(&root, 0);
    println!("NARROWEST window {narrowest} px");
    assert!(narrowest <= 700, "the window can be made narrower than 700 px: smallest {narrowest} px");
    // The code box follows the message text, which is as wide as the chat allows.
    let text_view = block.parent().expect("a code block sits in the message text");
    assert!(
        block.width() <= text_view.width(),
        "code box {} px wider than its text {} px",
        block.width(),
        text_view.width()
    );
    win.close();
}

/// The rail's items are pictures without text: a press on each one must still open its page (on 31 Dec 2026 the handler
/// waited for the button's text, and no item did anything). Nothing may lie over an item either.
#[test]
#[ignore = "isolated GTK display"]
fn every_rail_item_opens_its_page() {
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("every_rail_item_opens_its_page") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, store, None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let stack = widget::<gtk::Box>(&root, "chat-tabs")
        .ancestor(gtk::Stack::static_type())
        .unwrap()
        .downcast::<gtk::Stack>()
        .unwrap();
    assert_eq!(stack.visible_child_name().as_deref(), Some("chat"), "the window starts on the Chat page");
    wait_for(|| widget::<gtk::ToggleButton>(&root, "nav-0").width() > 0);
    // Chat last: it is the page already open.
    for (page, child, name) in [
        (PAGE_QUEUE, "browser", "Work queue"),
        (PAGE_SETTINGS, "settings", "Settings"),
        (PAGE_REVIEW, "browser", "Review"),
        (PAGE_MEMORY, "memory", "Memory"),
        (PAGE_HISTORY, "browser", "History"),
        (PAGE_FAILURES, "failures", "Failures"),
        (1, "browser", "Handoffs"),
        (3, "folders", "Folders"),
        (2, "browser", "Approvals"),
        (PAGE_USAGE, "browser", "Usage"),
        (PAGE_CHAT, "chat", "Chat"),
    ] {
        let item = widget::<gtk::ToggleButton>(&root, &format!("nav-{page}"));
        let middle = gtk::graphene::Point::new(item.width() as f32 / 2.0, item.height() as f32 / 2.0);
        let at = item.compute_point(&root, &middle).unwrap();
        let hit = root.pick(at.x().into(), at.y().into(), gtk::PickFlags::DEFAULT).unwrap();
        assert!(hit == *item.upcast_ref::<gtk::Widget>() || hit.is_ancestor(&item), "{name}: {hit:?} lies over it");
        assert_eq!((item.width(), item.height()), (34, 34), "{name}: the rail's buttons are squares");
        item.emit_clicked();
        assert_eq!(stack.visible_child_name().as_deref(), Some(child), "{name} opens its page");
        assert_eq!(widget::<gtk::Label>(&root, "page-heading").text().as_str(), name);
        // The page stays open while the window keeps refreshing itself.
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= 300);
        assert_eq!(stack.visible_child_name().as_deref(), Some(child), "{name} stays open");
    }
    win.close();
}

/// Everything drawn on the page lies inside `frame` (in window coordinates). What sits in a scrolled area may be longer
/// than the area (it scrolls), never wider than one that does not scroll sideways.
fn outside(root: &gtk::Widget, widget: &gtk::Widget, frame: (f32, f32, f32, f32), found: &mut Vec<String>) {
    if !widget.is_mapped() || widget.width() == 0 || widget.height() == 0 {
        return;
    }
    let Some(b) = widget.compute_bounds(root) else { return };
    let (left, top, right, bottom) = frame;
    if b.x() < left - 1. || b.y() < top - 1. || b.x() + b.width() > right + 1. || b.y() + b.height() > bottom + 1. {
        let name = widget.widget_name();
        found.push(format!(
            "{} {name} at {:.0},{:.0} size {:.0}x{:.0}",
            widget.type_().name(),
            b.x(),
            b.y(),
            b.width(),
            b.height()
        ));
        return;
    }
    let mut frame = frame;
    if let Some(scroll) = widget.downcast_ref::<gtk::ScrolledWindow>() {
        let (across, down) = scroll.policy();
        if across == gtk::PolicyType::Never {
            frame = (b.x(), f32::MIN, b.x() + b.width(), f32::MAX);
        } else {
            return;
        }
        if down == gtk::PolicyType::Never {
            frame = (frame.0, b.y(), frame.2, b.y() + b.height());
        }
    } else if widget.is::<gtk::TextView>() || widget.is::<gtk::Text>() || widget.is::<gtk::Scrollbar>() {
        return;
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        outside(root, &next, frame, found);
        child = next.next_sibling();
    }
}

/// The owner's theme and font, when given (ASSCODE_THEME_FROM: a folder with gtk.css and settings.ini).
fn owners_theme() {
    if let Some(from) = std::env::var_os("ASSCODE_THEME_FROM").map(PathBuf::from) {
        let to = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("gtk-4.0");
        fs::create_dir_all(&to).unwrap();
        fs::copy(from.join("gtk.css"), to.join("gtk.css")).unwrap();
        let settings = fs::read_to_string(from.join("settings.ini")).unwrap();
        let icons = std::env::var("ASSCODE_ICON_THEME").ok();
        let mut settings: Vec<String> = settings
            .lines()
            .filter(|line| !line.starts_with("gtk-xft-dpi"))
            .filter(|line| icons.is_none() || !line.starts_with("gtk-icon-theme-name"))
            .map(str::to_owned)
            .collect();
        settings.extend(icons.map(|name| format!("gtk-icon-theme-name={name}")));
        fs::write(to.join("settings.ini"), settings.join("\n")).unwrap();
    }
}

/// ASSCODE_TEXT: another text size than the owner's 120 %.
fn owners_text_size() -> Option<u16> {
    Some(std::env::var("ASSCODE_TEXT").map_or(120, |size| size.parse().unwrap()))
}

/// A stand-in for a Claude that is signed in, in the test's own home folder.
fn signed_in_claude() {
    let bin = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("claude"), "#!/bin/sh\necho '{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}'\n").unwrap();
    fs::set_permissions(bin.join("claude"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let path = std::env::var("PATH").unwrap();
    unsafe { std::env::set_var("PATH", format!("{}:{path}", bin.display())) };
}

/// Choose Claude, so the pages are measured with the crab on them.
fn choose_claude(root: &gtk::Widget, list: &str, crab: &str) {
    let pick = widget::<gtk::DropDown>(root, list);
    let find = || {
        let names = pick.model().unwrap();
        let name = |index| names.item(index).and_downcast::<gtk::StringObject>().unwrap().string();
        (0..names.n_items()).find(|index| name(*index) == "Claude")
    };
    wait_for(|| find().is_some());
    pick.set_selected(find().unwrap());
    wait_for(|| widget::<gtk::DrawingArea>(root, crab).is_mapped());
}

/// The owner's desktop tiles every window and never asks what size a program would like (1 January 2027: "make asscode
/// conform"). At each tile size every page must lie inside the window. ASSCODE_RESIZE is wlr-randr: the invisible
/// display keeps the window as large as itself, so its size is the tile's.
#[test]
#[ignore = "isolated GTK display that ASSCODE_RESIZE can resize"]
fn every_page_fits_every_tile() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("every_page_fits_every_tile") {
        return;
    }
    let randr = std::env::var_os("ASSCODE_RESIZE").expect("ASSCODE_RESIZE");
    owners_theme();
    signed_in_claude();
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    Layout { text_size: owners_text_size(), ..Default::default() }.save(&store).unwrap();
    // A chat with long lines, a code block and tool calls.
    let made = chat::create(&store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
    let turn = chat::send(&store, &made.id, "Make the window fit the tile it is given, whatever its size is").unwrap();
    let dir = store.join("chats").join(&made.id).join("turns").join(turn.to_string());
    let answer = format!(
        "{}\n\n```sh\ncargo test --locked --workspace -- --ignored --exact ui::tests::every_page_fits_every_tile --nocapture\n```\nDone.",
        "The layout follows the window, so long paragraphs wrap and nothing is cut off at the side. ".repeat(12)
    );
    fs::write(dir.join("stream.txt"), format!("[tool: bash {{\"command\":\"{}\"}}]\n{answer}", "x/".repeat(90)))
        .unwrap();
    let messages = store.join("chats").join(&made.id).join("messages.jsonl");
    let mut log = fs::read_to_string(&messages).unwrap();
    let message = chat::Message { role: "model".into(), text: answer, time: 1797070002, turn: Some(turn) };
    log.push_str(&serde_json::to_string(&message).unwrap());
    log.push('\n');
    fs::write(&messages, log).unwrap();
    chat::save_tabs(&store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(&store, Some(&made.id)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, store, None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let meters: Vec<asscode_providers::admission::Meter> = [
        ("Claude", "5 hours", Some(82.)),
        ("Claude", "weekly", Some(46.)),
        ("Claude", "Fable weekly", Some(9.)),
        ("OpenAI", "weekly", Some(100.)),
        ("OpenAI", "5 hours", None),
    ]
    .into_iter()
    .map(|(name, window, remaining)| asscode_providers::admission::Meter {
        name: name.into(),
        window: window.into(),
        remaining,
        note: "resets in 2 h 10 min".into(),
        ..Default::default()
    })
    .collect();
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from);
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    let mut wrong = Vec::new();
    // On a 2560x1440 desktop: half, quarter, tall quarter, eighth, a narrow strip, and back up to a whole screen.
    for (tile, width, height) in [
        ("half", 1272, 1384),
        ("quarter", 1272, 688),
        ("tall-quarter", 632, 1384),
        ("eighth", 632, 688),
        ("sixteenth", 632, 340),
        ("strip", 400, 1384),
        ("whole", 2544, 1384),
    ] {
        // ASSCODE_TILES=quarter,strip looks at those only, so several displays can share the work.
        if std::env::var("ASSCODE_TILES").is_ok_and(|only| !only.split(',').any(|one| one == tile)) {
            continue;
        }
        let done = std::process::Command::new(&randr)
            .args(["--output", "HEADLESS-1", "--custom-mode", &format!("{width}x{height}")])
            .status()
            .unwrap();
        assert!(done.success());
        settle(700);
        let (got_width, got_height) = win.surface().map(|s| (s.width(), s.height())).unwrap();
        println!("TILE {tile} {width}x{height}: surface {got_width}x{got_height}");
        for (page, name) in [
            (PAGE_CHAT, "chat"),
            (PAGE_QUEUE, "queue"),
            (1, "handoffs"),
            (3, "folders"),
            (PAGE_MEMORY, "memory"),
            (PAGE_FAILURES, "failures"),
            (PAGE_USAGE, "usage"),
            (PAGE_SETTINGS, "settings"),
            (-1, "compose"),
            (-2, "new-chat"),
        ] {
            match page {
                -1 => {
                    widget::<gtk::Button>(&root, "new-job").emit_clicked();
                    choose_claude(&root, "provider", "job-crab");
                }
                -2 => {
                    widget::<gtk::ToggleButton>(&root, &format!("nav-{PAGE_CHAT}")).emit_clicked();
                    widget::<gtk::Button>(&root, "new-chat").emit_clicked();
                    choose_claude(&root, "chat-provider", "chat-crab");
                }
                page => widget::<gtk::ToggleButton>(&root, &format!("nav-{page}")).emit_clicked(),
            }
            if page == PAGE_CHAT {
                // The first tab: the chat with text in it.
                let tab = widget::<gtk::Box>(&root, "chat-tabs").first_child().unwrap().first_child().unwrap();
                tab.downcast::<gtk::ToggleButton>().unwrap().emit_clicked();
            }
            settle(250);
            fill_meters(&widget(&root, "side-meters"), &meters, false);
            fill_meters(&widget(&root, "usage-meters"), &meters, true);
            settle(150);
            let (least_width, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
            let (least_height, _, _, _) = win.measure(gtk::Orientation::Vertical, width);
            let mut found = Vec::new();
            outside(&root, &win.child().unwrap(), (0., 0., width as f32, height as f32), &mut found);
            println!("TILE {tile} {name}: needs {least_width}x{least_height}, outside: {found:?}");
            if least_width > width || least_height > height || !found.is_empty() {
                wrong.push(format!("{tile} {name}: needs {least_width}x{least_height} of {width}x{height}; {found:?}"));
            }
            if let Some(dir) = &proof {
                wait_for(|| capture_view(&win, &root, &dir.join(format!("{tile}-{name}.png"))).is_ok());
            }
        }
    }
    win.close();
    assert!(wrong.is_empty(), "{} pages do not fit:\n{}", wrong.len(), wrong.join("\n"));
}

/// The plan rings stand at the bottom of the rail, often at the bottom edge of the screen: what each says opens above it.
#[test]
#[ignore = "isolated GTK display"]
fn ring_tips_open_above() {
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("ring_tips_open_above") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, store, None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    settle(1500);
    let meters: Vec<asscode_providers::admission::Meter> = ["5 hours", "weekly", "Fable weekly"]
        .into_iter()
        .map(|window| asscode_providers::admission::Meter {
            name: "Claude".into(),
            window: window.into(),
            remaining: Some(46.),
            note: "resets in 2 h 10 min".into(),
            ..Default::default()
        })
        .collect();
    let rings = widget::<gtk::Box>(&root, "side-meters");
    fill_meters(&rings, &meters, false);
    settle(300);
    let mut ring = rings.first_child();
    let mut seen = 0;
    while let Some(one) = ring {
        assert_eq!(one.tooltip_text(), None, "GTK's own tooltip would open a second one, below");
        let pointer = one
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|found| found.ok()?.downcast::<gtk::EventControllerMotion>().ok())
            .next()
            .expect("the ring follows the pointer");
        let tip = one.first_child().and_downcast::<gtk::Popover>().expect("the ring has a tip");
        assert!(!tip.is_visible());
        pointer.emit_by_name::<()>("enter", &[&5f64, &5f64]);
        wait_for(|| tip.is_visible() && tip.height() > 0);
        settle(300);
        let popup = tip.surface().and_downcast::<gtk::gdk::Popup>().unwrap();
        let top = one.compute_bounds(&win).unwrap().y() + win.surface_transform().1 as f32;
        let (from, to) = (popup.position_y(), popup.position_y() + popup.height());
        println!("TIP {seen}: {from}..{to}, ring from {top}, window {}", win.height());
        if let Some(dir) = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from) {
            wait_for(|| capture_view(&tip, &tip, &dir.join(format!("tip-{seen}.png"))).is_ok());
        }
        assert!(from >= 0 && to as f32 <= top, "the tip is not above its ring: {from}..{to}, ring from {top}");
        pointer.emit_by_name::<()>("leave", &[]);
        wait_for(|| !tip.is_visible());
        seen += 1;
        ring = one.next_sibling();
    }
    assert_eq!(seen, 3);
    // New figures while a tip is open: the old ring goes, its tip with it.
    fill_meters(&rings, &meters, false);
    settle(700);
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn window_fits_a_quarter_screen() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("window_fits_a_quarter_screen") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let mut ids = Vec::new();
    for _ in 1..=3 {
        ids.push(
            chat::create(&store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap().id,
        );
    }
    chat::save_tabs(&store, &ids).unwrap();
    chat::save_focus(&store, Some(&ids[0])).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    // Every page, one after another: the window must be able to shrink to a quarter screen on each of them.
    // A quarter of a 1440 px screen is 360 px; above that, tiling cuts the window off.
    let page_stack = widget::<gtk::Box>(&root, "chat-tabs")
        .ancestor(gtk::Stack::static_type())
        .unwrap()
        .downcast::<gtk::Stack>()
        .unwrap();
    let mut worst = (0, String::new());
    for page in [
        "chat",
        "browser",
        "compose",
        "settings",
        "memory",
        "failures",
        "folders",
        "usage",
        "review",
        "history",
        "handoffs",
        "approvals",
    ] {
        if page_stack.child_by_name(page).is_none() {
            continue;
        }
        page_stack.set_visible_child_name(page);
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= 700);
        let (narrowest, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
        println!("QUARTER page {page} minimum {narrowest} px");
        if narrowest > worst.0 {
            worst = (narrowest, page.to_owned());
        }
    }
    println!("QUARTER widest minimum {} px on page {}", worst.0, worst.1);
    assert!(worst.0 <= 360, "the window cannot shrink to a quarter screen: page {} needs {} px", worst.1, worst.0);
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn session_tabs() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("session_tabs") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let mut ids = Vec::new();
    for n in 1..=40 {
        let made = chat::create(&store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
        let mut saved = chat::load(&store, &made.id).unwrap();
        saved.title = format!("Session {n}: a long title that would make a gigantic tab without the pinned size");
        chat::save(&store, &saved).unwrap();
        ids.push(made.id);
    }
    chat::save_tabs(&store, &ids).unwrap();
    chat::save_focus(&store, Some(&ids[3])).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    show_chat_page(&root);
    let strip = widget::<gtk::Box>(&root, "chat-tabs");
    let title_line = widget::<gtk::Label>(&root, "chat-title");
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from);
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    wait_for(|| strip.observe_children().n_items() == 40 && title_line.text().contains("Session 4"));
    win.set_default_size(1000, 700);
    wait_for(|| win.width() >= 900);
    settle(600);
    // Pinned size: every tab button is the same width, well under the old gigantic label.
    let mut widths = Vec::new();
    let mut child = strip.first_child();
    while let Some(pair) = child {
        let button = pair.first_child().unwrap().downcast::<gtk::ToggleButton>().unwrap();
        let close = pair.last_child().unwrap();
        assert!(!close.is_visible(), "the x must stay hidden until a right click");
        widths.push(button.width());
        child = pair.next_sibling();
    }
    assert_eq!(widths.len(), 40);
    // Right click on the first tab shows its x; the hover title is the full session title.
    let first_pair = strip.first_child().unwrap();
    let gestures = first_pair.observe_controllers();
    let mut fired = 0;
    for i in 0..gestures.n_items() {
        if let Some(click) = gestures.item(i).and_then(|c| c.downcast::<gtk::GestureClick>().ok())
            && click.button() == 3
        {
            click.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
            fired += 1;
        }
    }
    assert_eq!(fired, 1, "the tab has one click gesture");
    assert!(first_pair.last_child().unwrap().is_visible(), "right click must show the x");
    let first_button = first_pair.first_child().unwrap().downcast::<gtk::ToggleButton>().unwrap();
    assert!(first_button.tooltip_text().unwrap_or_default().contains("Session 1"), "hover title");
    // Browser-style tabs: nearly square and the same size, so many fit in a row.
    assert!(widths.iter().all(|w| *w == widths[0] && *w <= 40), "tab widths {widths:?}");
    eprintln!("TABS tab width {} px, 40 tabs", widths[0]);
    assert!(title_line.text().contains("Session 4"), "title line shows {:?}", title_line.text());
    if let Some(dir) = &proof {
        wait_for(|| capture_view(&win, &win.child().unwrap(), &dir.join("tabs-wide.png")).is_ok());
    }
    // Overflowing tabs: the scrollbar takes its own row and shows, the tabs are not covered.
    let scroll = strip.ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let adj = scroll.hadjustment();
    eprintln!("TABS overflow: upper {} page {}", adj.upper(), adj.page_size());
    assert!(adj.upper() > adj.page_size() + 1.0, "40 tabs should overflow the row");
    let bar = widget::<gtk::Scrollbar>(&root, "chat-tabs-bar");
    wait_for(|| bar.is_mapped() && bar.height() > 0);
    // The bar starts below the tab row, so it cannot cover a tab.
    let top_of_bar = bar.compute_point(&scroll, &gtk::graphene::Point::new(0.0, 0.0)).unwrap().y();
    eprintln!(
        "TABS overflow bar: mapped, height {}, top {} below the tab row ({} px)",
        bar.height(),
        top_of_bar,
        scroll.height()
    );
    assert!(top_of_bar >= scroll.height() as f32 - 0.5, "the scrollbar covers a tab");
    if let Some(dir) = &proof {
        wait_for(|| capture_view(&win, &win.child().unwrap(), &dir.join("tabs-overflow.png")).is_ok());
    }
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn session_tabs_few() {
    use asscode_core::chat;
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("session_tabs_few") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let mut ids = Vec::new();
    for n in 1..=3 {
        let made = chat::create(&store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
        let mut saved = chat::load(&store, &made.id).unwrap();
        saved.title = format!("Session {n}");
        chat::save(&store, &saved).unwrap();
        ids.push(made.id);
    }
    chat::save_tabs(&store, &ids).unwrap();
    chat::save_focus(&store, Some(&ids[0])).unwrap();
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    show_chat_page(&root);
    let strip = widget::<gtk::Box>(&root, "chat-tabs");
    wait_for(|| strip.observe_children().n_items() == 3);
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    settle(600);
    let scroll = strip.ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let adj = scroll.hadjustment();
    eprintln!("TABS few: upper {} page {}", adj.upper(), adj.page_size());
    assert!(adj.upper() <= adj.page_size() + 1.0, "3 tabs should fit");
    let bar = widget::<gtk::Scrollbar>(&root, "chat-tabs-bar");
    eprintln!("TABS few bar: mapped {} height {}", bar.is_mapped(), bar.height());
    assert!(!bar.is_mapped() && bar.height() == 0, "no scrollbar while the tabs fit");
    let proof = std::env::var_os("ASSCODE_LONG_PROOF").map(PathBuf::from);
    if let Some(dir) = &proof {
        wait_for(|| capture_view(&win, &win.child().unwrap(), &dir.join("tabs-few.png")).is_ok());
    }
    win.close();
}

/// A chat with these messages (role, text), open in a tab.
fn chat_with(store: &std::path::Path, title: &str, messages: &[(&str, &str)]) -> PathBuf {
    use asscode_core::chat;
    let mut made = chat::create(store, asscode_providers::Provider::Claude, Some("test model".into()), None).unwrap();
    made.title = title.into();
    chat::save(store, &made).unwrap();
    chat::save_tabs(store, std::slice::from_ref(&made.id)).unwrap();
    chat::save_focus(store, Some(&made.id)).unwrap();
    let log = store.join("chats").join(&made.id).join("messages.jsonl");
    messages.iter().for_each(|(role, text)| say(&log, role, text));
    log
}

fn say(log: &std::path::Path, role: &str, text: &str) {
    use std::io::Write;
    let message = asscode_core::chat::Message { role: role.into(), text: text.into(), time: 1_798_800_000, turn: None };
    let mut file = fs::OpenOptions::new().create(true).append(true).open(log).unwrap();
    writeln!(file, "{}", serde_json::to_string(&message).unwrap()).unwrap();
}

/// Every line of the conversation is tinted when it is the owner's, his name and code boxes included, and only then.
/// Returns how many lines each speaker has.
#[track_caller]
fn check_tint(view: &gtk::TextView) -> std::collections::HashMap<&'static str, usize> {
    let buffer = view.buffer();
    let (mut speaker, mut seen) = ("", std::collections::HashMap::new());
    for line in 0..buffer.line_count() {
        let start = buffer.iter_at_line(line).unwrap();
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let text = buffer.slice(&start, &end, true);
        let names = ["You", "You · correction", "AssCode", "Claude", "Answer so far (cut off)"];
        // An answer can hold a line that only says "You"; a name is drawn with its own tag.
        let named = start.tags().iter().any(|tag| tag.name().is_some_and(|tag| tag == "who"));
        if let Some(name) = names.into_iter().find(|name| named && *name == text) {
            speaker = name;
        }
        let tint = start.tags().into_iter().filter_map(|tag| tag.paragraph_background_rgba()).next_back();
        let his = speaker.starts_with("You") && !text.is_empty();
        assert_eq!(tint.is_some(), his, "line {line} of {speaker}: {text:?}");
        if let Some(tint) = tint {
            assert!((0.1..0.3).contains(&tint.alpha()), "the glass must show through: {tint}");
        }
        *seen.entry(speaker).or_insert(0) += 1;
        if text.contains('\u{fffc}') {
            *seen.entry(if his { "his code" } else { "other code" }).or_insert(0) += 1;
        }
    }
    seen
}

#[test]
#[ignore = "isolated GTK display"]
fn the_owners_messages_are_tinted() {
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("the_owners_messages_are_tinted") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    let long = "A sentence that fills the conversation. ".repeat(150);
    let mut messages: Vec<(&str, &str)> = [("you", long.as_str()), ("model", long.as_str())].repeat(12);
    messages.extend([
        ("you", "Look at this\n\nAttached: picture.png (2 MB)\n\n```sh\nmake\n```\nand tell me"),
        ("model", "**What it shows**\n- a list\n\n```sh\nmake\n```\nYou"),
        ("steer", "No, the other one"),
        ("cut", "Half an answer"),
        ("error", "Stopped by you."),
    ]);
    let log = chat_with(&store, "Tint", &messages);
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let view = widget::<gtk::TextView>(&root, "chat-view");
    let text = || {
        let buffer = view.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    wait_for(|| text().contains("Stopped by you."));
    let seen = check_tint(&view);
    for name in ["You", "You · correction", "AssCode", "Answer so far (cut off)", "his code"] {
        assert!(seen.get(name).is_some_and(|lines| *lines > 0), "{name} is not shown: {seen:?}");
    }
    // New messages are added to what is there.
    say(&log, "model", "A new answer");
    say(&log, "you", "A new question\n\n```\ncode\n```");
    wait_for(|| text().contains("A new question"));
    check_tint(&view);
    say(&log, "error", "A new notice");
    wait_for(|| text().contains("A new notice"));
    check_tint(&view);
    // Earlier messages draw everything again.
    let before = text().len();
    widget::<gtk::Button>(&root, "chat-earlier").emit_clicked();
    wait_for(|| text().len() > before);
    check_tint(&view);
    win.close();
}

#[test]
#[ignore = "isolated GTK display"]
fn title_and_store_path_are_easy_to_read() {
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("title_and_store_path_are_easy_to_read") {
        return;
    }
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    chat_with(&store, "A title", &[("you", "hello")]);
    open(&app, store.clone(), None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let title = widget::<gtk::Label>(&root, "chat-title");
    wait_for(|| title.text() == "A title");
    assert!(!title.has_css_class("dim-label"));
    assert_eq!(title.ellipsize(), gtk::pango::EllipsizeMode::End);
    let bold = title.attributes().is_some_and(|all| {
        all.attributes().iter().any(|one| {
            one.downcast_ref::<gtk::pango::AttrInt>()
                .is_some_and(|one| one.type_() == gtk::pango::AttrType::Weight && one.value() == 600)
        })
    });
    assert!(bold, "the title is not semibold");

    assert!(!has_label_starting(&root, "Local store:"), "the path still stands at the bottom of the window");
    let path = widget::<gtk::Label>(&root, "store-path");
    assert_eq!(path.text(), store.display().to_string());
    assert!(path.is_selectable());
    show_page(&root, "settings");
    wait_for(|| path.is_mapped());
    widget::<gtk::Button>(&root, "copy-store-path").emit_clicked();
    let copied = Rc::new(RefCell::new(None));
    let got = Rc::clone(&copied);
    path.clipboard().read_text_async(gio::Cancellable::NONE, move |text| *got.borrow_mut() = text.ok().flatten());
    wait_for(|| copied.borrow().is_some());
    assert_eq!(copied.borrow().as_deref(), Some(store.display().to_string().as_str()));
    win.close();
}

/// Pictures of one chat and the Settings page at three tile sizes, for the eye (ASSCODE_LONG_PROOF: where they go).
#[test]
#[ignore = "isolated GTK display that ASSCODE_RESIZE can resize"]
fn chat_pictures() {
    use std::os::unix::fs::PermissionsExt;
    if !in_own_process("chat_pictures") {
        return;
    }
    let randr = std::env::var_os("ASSCODE_RESIZE").expect("ASSCODE_RESIZE");
    let proof = PathBuf::from(std::env::var_os("ASSCODE_LONG_PROOF").expect("ASSCODE_LONG_PROOF"));
    owners_theme();
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    Layout { text_size: owners_text_size(), ..Default::default() }.save(&store).unwrap();
    chat_with(
        &store,
        "Why the water shader flickers at the shore",
        &[
            ("you", "The water flickers at the shore, can you look at it?\n\n```sh\nmake shaders\n```"),
            (
                "model",
                "I compared the two captures and found the cause.\n\n**What it shows**\n\
                 - **Depth:** the shore and the water are at nearly the same depth, so which one wins changes from frame to frame.\n\
                 - The flicker stops as soon as the camera stands still, and comes back with the smallest movement.\n\
                 - It is the same on both quality settings.\n\n\
                 **What I changed**\nThe water now sits a little lower where it meets the land.\n\n\
                 **Live changes:** I switched the preview to the new shader.\n\n## Still open\n\
                 1. Waves at night\n2. The far shore",
            ),
            ("steer", "Leave the far shore alone"),
            ("error", "Stopped by you."),
        ],
    );
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).unwrap();
    open(&app, store, None).unwrap();
    let win = app.active_window().unwrap();
    let root = win.clone().upcast::<gtk::Widget>();
    let settle = |ms: u128| {
        let since = Instant::now();
        wait_for(|| since.elapsed().as_millis() >= ms);
    };
    let scroll = widget::<gtk::TextView>(&root, "chat-view")
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    for (tile, width, height) in [("half", 1272, 1384), ("quarter", 1272, 688), ("sixteenth", 632, 340)] {
        let size = format!("{width}x{height}");
        let done = std::process::Command::new(&randr).args(["--output", "HEADLESS-1", "--custom-mode", &size]).status();
        assert!(done.unwrap().success());
        show_chat_page(&root);
        settle(1000);
        let shoot = |name: &str| {
            let path = proof.join(format!("{tile}-{name}.png"));
            wait_for(|| capture_view(&win, &root, &path).is_ok());
        };
        shoot("chat-end");
        scroll.vadjustment().set_value(0.);
        settle(400);
        shoot("chat-top");
        show_page(&root, "settings");
        settle(400);
        shoot("settings");
    }
    win.close();
}
