//! Desktop notifications (what notify-send does: org.freedesktop.Notifications over D-Bus): a 10-second popup that
//! stays in the desktop's notification history, for the moments AssCode needs the owner or has finished something.
//! Runs as a thread of the supervisor (one per store, and it keeps running while jobs do, also with the window
//! closed). Only changes are announced: whatever was already pending when it started stays quiet.
use gtk::glib::prelude::ToVariant;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// How long the popup stays on screen (the notification itself stays in the history).
const POPUP_MS: i32 = 10_000;

/// What a click on a notification opens in the AssCode window (written to STORE/open-request.json).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Target {
    /// The desktop page (backend page numbers).
    pub page: i32,
    /// A job to select there.
    #[serde(default)]
    pub key: Option<String>,
    /// A chat to open.
    #[serde(default)]
    pub chat: Option<String>,
}

fn job(key: &str) -> Target {
    Target { page: crate::backend::PAGE_REVIEW, key: Some(key.to_owned()), chat: None }
}

fn page(page: i32) -> Target {
    Target { page, key: None, chat: None }
}

/// Where the window is asked to go (the supervisor writes it on a click; the window takes it).
fn request_path(store: &Path) -> PathBuf {
    store.join("open-request.json")
}

/// The window's side: the pending request, if any (taken, so it is acted on once).
pub fn take_open_request(store: &Path) -> Option<Target> {
    let path = request_path(store);
    let bytes = fs::read(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_slice(&bytes).ok()
}

/// What the notifier looks at, at one moment.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Snapshot {
    /// Job key -> (state, title, reason).
    pub jobs: BTreeMap<String, (String, String, String)>,
    /// Chat id -> (answering now, title).
    pub chats: BTreeMap<String, (bool, String)>,
    /// Pending question id -> question.
    pub questions: BTreeMap<String, String>,
    /// Pending command approval id -> command name.
    pub approvals: BTreeMap<String, String>,
    /// Pending setting request id -> setting.
    pub requests: BTreeMap<String, String>,
    /// Rule changes a model proposed, waiting for the owner (id -> file).
    pub rule_changes: BTreeMap<String, String>,
}

fn short(text: &str, length: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > length {
        format!("{}…", line.chars().take(length).collect::<String>())
    } else {
        line.to_owned()
    }
}

/// The notifications for what changed between two snapshots: (title, body, what a click opens).
pub fn changes(before: &Snapshot, now: &Snapshot) -> Vec<(String, String, Target)> {
    let mut out = Vec::new();
    for (key, (state, title, reason)) in &now.jobs {
        let was = before.jobs.get(key).map(|(state, ..)| state.as_str());
        if was == Some(state.as_str()) {
            continue;
        }
        match state.as_str() {
            "waiting_review" => out.push(("Job ready for review".to_owned(), short(title, 120), job(key))),
            "failed" => {
                out.push(("Job failed".to_owned(), format!("{} — {}", short(title, 80), short(reason, 120)), job(key)))
            }
            "blocked" => {
                out.push(("Job blocked".to_owned(), format!("{} — {}", short(title, 80), short(reason, 120)), job(key)))
            }
            _ => {}
        }
    }
    for (id, (answering, title)) in &now.chats {
        if !answering && before.chats.get(id).is_some_and(|(was, _)| *was) {
            let target = Target { page: crate::backend::PAGE_CHAT, key: None, chat: Some(id.clone()) };
            out.push(("Answer ready".to_owned(), format!("Chat: {}", short(title, 120)), target));
        }
    }
    for (id, question) in &now.questions {
        if !before.questions.contains_key(id) {
            // The window shows waiting questions by itself: opening it is enough.
            out.push(("A model asks you".to_owned(), short(question, 200), page(crate::backend::PAGE_CHAT)));
        }
    }
    for (id, name) in &now.approvals {
        if !before.approvals.contains_key(id) {
            out.push(("Command waiting for your approval".to_owned(), short(name, 120), page(2)));
        }
    }
    for (id, setting) in &now.requests {
        if !before.requests.contains_key(id) {
            out.push((
                if setting == "announce" {
                    "A model wants to tell you something".to_owned()
                } else {
                    format!("A model asks to switch on {setting}")
                },
                "Click to answer in AssCode.".to_owned(),
                page(crate::backend::PAGE_CHAT),
            ));
        }
    }
    for (id, file) in &now.rule_changes {
        if !before.rule_changes.contains_key(id) {
            let target = Target { page: 2, key: Some(format!("rule:{id}")), chat: None };
            out.push(("Rule change waiting for your approval".to_owned(), short(file, 120), target));
        }
    }
    out
}

/// The store as it is now (anything unreadable is simply left out).
pub fn snapshot(store: &Path) -> Snapshot {
    let mut now = Snapshot::default();
    let online = asscode_core::supervisor::online(store).unwrap_or(false);
    if let Ok(queue) = asscode_core::queue::Queue::open(store, false)
        && let Ok(tasks) = queue.list(online)
    {
        for task in tasks {
            now.jobs.insert(task.key, (task.state, task.title, task.reason));
        }
    }
    for chat in asscode_core::chat::list(store) {
        let answering = asscode_core::chat::running(store, &chat.id).is_some();
        now.chats.insert(chat.id, (answering, chat.title));
    }
    // Decisions asked together are one window, so one notification.
    for question in asscode_store::questions::pending(store) {
        let text = if question.of > 1 {
            format!("{} decisions: {}", question.of, question.question)
        } else {
            question.question.clone()
        };
        now.questions.entry(question.window_key().to_owned()).or_insert(text);
    }
    if let Ok(approvals) = asscode_store::approvals::Approvals::open(store, false)
        && let Ok(pending) = approvals.list()
    {
        for request in pending.into_iter().filter(|request| request.state == "pending") {
            now.approvals.insert(request.id.to_string(), request.name);
        }
    }
    for request in asscode_store::settings::pending(store).into_iter().filter(|r| r.setting != "desktop") {
        now.requests.insert(request.id, request.setting);
    }
    for proposal in asscode_mcp::rule_changes::pending(store) {
        now.rule_changes.insert(proposal.id, proposal.shown);
    }
    now
}

/// One desktop notification: a 10-second popup that stays in the history (not transient), under AssCode's name;
/// clicking it ("default" action) opens AssCode. Returns the notification's id.
pub fn send(title: &str, body: &str) -> anyhow::Result<u32> {
    use gtk::{gio, glib};
    // Tests: written to a file instead of shown (ASSCODE_NOTIFY_LOG), so the live loop is checked without popups.
    if let Some(log) = std::env::var_os("ASSCODE_NOTIFY_LOG") {
        use std::io::Write;
        let mut file = fs::OpenOptions::new().create(true).append(true).open(log)?;
        writeln!(file, "{title}\t{body}")?;
        return Ok(1);
    }
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let hints = glib::VariantDict::new(None);
    hints.insert("desktop-entry", "org.asscode.Desktop");
    let parameters = glib::Variant::tuple_from_iter([
        "AssCode".to_variant(),
        0u32.to_variant(),
        "org.asscode.Desktop".to_variant(),
        title.to_variant(),
        body.to_variant(),
        vec!["default".to_owned(), "Open in AssCode".to_owned()].to_variant(),
        hints.end(),
        POPUP_MS.to_variant(),
    ]);
    let reply = bus.call_sync(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "Notify",
        Some(&parameters),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )?;
    reply
        .get::<(u32,)>()
        .map(|(id,)| id)
        .ok_or_else(|| anyhow::anyhow!("unexpected reply from the notification service"))
}

/// A click: tell the window where to go, then open AssCode (an open window comes to the front; otherwise it starts).
/// `token` is the desktop's activation token for this click, which lets the window take focus on Wayland.
fn open(store: &Path, target: &Target, token: Option<&str>) {
    use gtk::gio::{self, prelude::*};
    if let Ok(bytes) = serde_json::to_vec(target) {
        let temporary = store.join("open-request.json.new");
        if fs::write(&temporary, bytes).is_ok() {
            let _ = fs::rename(&temporary, request_path(store));
        }
    }
    let Some(app) = gio::DesktopAppInfo::new("org.asscode.Desktop.desktop") else { return };
    let context = gio::AppLaunchContext::new();
    if let Some(token) = token {
        context.setenv("XDG_ACTIVATION_TOKEN", token);
        context.setenv("DESKTOP_STARTUP_ID", token);
    }
    let _ = app.launch(&[], Some(&context));
}

/// The owner's own store (notifications are for it; test stores stay quiet). ASSCODE_NOTIFY decides when set:
/// `1` notifies, any other value (`0`) never does. It once counted as "on" whatever its value, so a test that set
/// ASSCODE_NOTIFY=0 sent the owner a real notification, and clicking it opened the app on the test's store.
fn is_owners_store(store: &Path) -> bool {
    notify_allowed(std::env::var_os("ASSCODE_NOTIFY").as_deref(), store)
}

fn notify_allowed(setting: Option<&std::ffi::OsStr>, store: &Path) -> bool {
    if let Some(setting) = setting {
        return setting == "1";
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    match (data.map(|data| data.join("asscode")).and_then(|path| path.canonicalize().ok()), store.canonicalize()) {
        (Some(owners), Ok(store)) => owners == store,
        _ => false,
    }
}

/// Watch the store every 2 seconds and announce what changed; a click on a notification opens what it is about.
/// Runs its own GLib main loop (in this thread), which delivers the clicks.
pub fn watch(store: PathBuf) {
    use gtk::{gio, glib};
    use std::{cell::RefCell, collections::HashMap, rc::Rc};
    if !is_owners_store(&store) {
        return;
    }
    // The process's default main context (the supervisor uses no other GLib loop): timeout_add_local attaches there,
    // and the click signals are delivered there.
    let context = glib::MainContext::default();
    let outcome = context.with_thread_default(|| {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
        let targets: Rc<RefCell<HashMap<u32, Target>>> = Rc::default();
        let tokens: Rc<RefCell<HashMap<u32, String>>> = Rc::default();
        // The desktop sends the click's activation token just before the click itself.
        let token_sink = Rc::clone(&tokens);
        let _tokens = bus.subscribe_to_signal(
            Some("org.freedesktop.Notifications"),
            Some("org.freedesktop.Notifications"),
            Some("ActivationToken"),
            Some("/org/freedesktop/Notifications"),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some((id, token)) = signal.parameters.get::<(u32, String)>() {
                    token_sink.borrow_mut().insert(id, token);
                }
            },
        );
        let clicked = Rc::clone(&targets);
        let click_store = store.clone();
        let click_tokens = Rc::clone(&tokens);
        let _clicks = bus.subscribe_to_signal(
            Some("org.freedesktop.Notifications"),
            Some("org.freedesktop.Notifications"),
            Some("ActionInvoked"),
            Some("/org/freedesktop/Notifications"),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some((id, action)) = signal.parameters.get::<(u32, String)>() else { return };
                if action != "default" {
                    return;
                }
                if let Some(target) = clicked.borrow_mut().remove(&id) {
                    let token = click_tokens.borrow_mut().remove(&id);
                    open(&click_store, &target, token.as_deref());
                }
            },
        );
        let before = RefCell::new(snapshot(&store));
        let _source = glib::timeout_add_local(Duration::from_secs(2), move || {
            let now = snapshot(&store);
            for (title, body, target) in changes(&before.borrow(), &now).into_iter().take(5) {
                if let Ok(id) = send(&title, &body) {
                    let mut targets = targets.borrow_mut();
                    // Notifications closed long ago are not clicked any more: keep the map small.
                    if targets.len() > 200 {
                        targets.clear();
                    }
                    targets.insert(id, target);
                }
            }
            *before.borrow_mut() = now;
            glib::ControlFlow::Continue
        });
        glib::MainLoop::new(Some(&glib::MainContext::default()), false).run();
    });
    if let Err(error) = outcome {
        eprintln!("notifications are off: {error}");
    }
}

#[cfg(test)]
mod setting_tests {
    use super::*;

    #[test]
    fn the_notify_setting_means_what_it_says() {
        let store = tempfile::tempdir().unwrap();
        assert!(notify_allowed(Some(std::ffi::OsStr::new("1")), store.path()));
        assert!(!notify_allowed(Some(std::ffi::OsStr::new("0")), store.path()), "0 is off, never on");
        assert!(!notify_allowed(Some(std::ffi::OsStr::new("")), store.path()));
        assert!(!notify_allowed(None, store.path()), "a store that is not the owner's stays quiet");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_commands_finish_quietly() {
        let store = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let before = snapshot(store.path());
        for (id, result) in
            [("b1", r#"{"code":0}"#), ("b2", r#"{"code":1}"#), ("b3", r#"{"timed_out":true}"#), ("b4", "{}")]
        {
            let dir = asscode_mcp::background::jobs_dir(store.path()).join(id);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("spec.json"), r#"{"command":"sample"}"#).unwrap();
            fs::write(dir.join("done.json"), result).unwrap();
            assert!(changes(&before, &snapshot(store.path())).is_empty());
            assert_eq!(fs::read_to_string(dir.join("done.json")).unwrap(), result);
        }
    }

    #[test]
    fn only_changes_are_announced() {
        let mut before = Snapshot::default();
        before.jobs.insert("j1".into(), ("running".into(), "Bake the barrels".into(), String::new()));
        before.jobs.insert("j2".into(), ("waiting_review".into(), "Old job".into(), String::new()));
        before.chats.insert("c1".into(), (true, "Fix the menu".into()));
        before.questions.insert("q1".into(), "Old question?".into());
        let mut now = before.clone();
        assert!(changes(&before, &now).is_empty(), "nothing changed, nothing said");
        now.jobs.insert("j1".into(), ("waiting_review".into(), "Bake the barrels".into(), String::new()));
        now.jobs.insert("j3".into(), ("failed".into(), "Render".into(), "worker exceeded its time budget".into()));
        now.chats.insert("c1".into(), (false, "Fix the menu".into()));
        now.questions.insert("q2".into(), "Which colour?".into());
        now.approvals.insert("7".into(), "deploy".into());
        now.requests.insert("r1".into(), "network".into());
        now.rule_changes.insert("r1".into(), "AGENTS.md".into());
        let said = changes(&before, &now);
        let titles: Vec<&str> = said.iter().map(|(title, ..)| title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Job ready for review",
                "Job failed",
                "Answer ready",
                "A model asks you",
                "Command waiting for your approval",
                "A model asks to switch on network",
                "Rule change waiting for your approval",
            ]
        );
        assert_eq!(said[6].2, Target { page: 2, key: Some("rule:r1".into()), chat: None });
        assert!(said[1].1.contains("time budget") && said[3].1 == "Which colour?");
        // A click opens the thing: the job in Review, the chat, the Approvals page.
        assert_eq!(said[0].2, Target { page: crate::backend::PAGE_REVIEW, key: Some("j1".into()), chat: None });
        assert_eq!(said[2].2.chat.as_deref(), Some("c1"));
        assert_eq!(said[4].2.page, 2);
        assert!(!titles.iter().any(|title| title.contains("Old")), "what was already there stays quiet");
    }
}

#[cfg(test)]
mod live {
    /// Sends one real notification to the desktop (manual check: cargo test -- --ignored sends_a_real_notification).
    #[test]
    #[ignore = "shows a notification on the desktop"]
    fn sends_a_real_notification() {
        super::send(
            "AssCode notifications work",
            "This is a test: a 10-second popup that stays in your notification history.",
        )
        .unwrap();
    }
}

#[cfg(test)]
mod live_loop {
    /// The notifier as it runs: a real supervisor on a scratch store announces a new question within its 2 s tick.
    /// (A rewrite once left the loop running without ever ticking; only this catches that.)
    #[test]
    #[ignore = "starts a real supervisor from target/debug/asscode-desktop"]
    fn the_running_notifier_announces_changes() {
        let exe = std::env::current_exe()
            .unwrap()
            .ancestors()
            .map(|dir| dir.join("debug/asscode-desktop"))
            .find(|path| path.is_file())
            .expect("cargo build first");
        let dir = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let store = dir.path().join("store");
        std::fs::create_dir_all(store.join("questions")).unwrap();
        std::fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let log = dir.path().join("notifications.log");
        let mut supervisor = std::process::Command::new(&exe)
            .arg("--supervise")
            .arg(&store)
            .env("ASSCODE_NOTIFY", "1")
            .env("ASSCODE_NOTIFY_LOG", &log)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::write(store.join("questions/q1797100000000000009.json"),
            r#"{"id":"q1797100000000000009","question":"Is the loop alive?","options":[{"label":"A","description":""},{"label":"B","description":""}],"multiple":false,"origin":"/tmp","time":1797100000}"#).unwrap();
        let mut said = String::new();
        for _ in 0..50 {
            said = std::fs::read_to_string(&log).unwrap_or_default();
            if !said.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for _ in 0..50 {
            if !asscode_core::supervisor::online(&store).unwrap_or(false) {
                break;
            }
            let _ = asscode_core::supervisor::request_stop(&store);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = supervisor.kill();
        let _ = supervisor.wait();
        assert_eq!(said.trim(), "A model asks you\tIs the loop alive?");
    }
}
