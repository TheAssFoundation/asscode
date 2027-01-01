//! The start of the long window test, and its jobs, approvals and handoffs.
use super::*;

/// The open window and the private folders behind it. The parts of the test follow each other in one window, as an
/// operator's day does, so their order matters.
pub(super) struct Story {
    pub(super) sandbox: tempfile::TempDir,
    pub(super) config_home: PathBuf,
    pub(super) store: PathBuf,
    pub(super) window: gtk::Window,
    pub(super) root: gtk::Widget,
    pub(super) export: PathBuf,
    pub(super) project: PathBuf,
    pub(super) asked: PathBuf,
    pub(super) approval: i64,
    pub(super) notice: gtk::Label,
    pub(super) detail: gtk::TextView,
    pub(super) records: gtk::ListBox,
}

pub(super) fn start() -> Story {
    gtk::init().unwrap();
    let sandbox = tempfile::tempdir().unwrap();
    let store = sandbox.path().join("store");
    let export = sandbox.path().join("export.json");
    fs::write(
        &export,
        serde_json::to_vec(&json!({
            "info": {"id": "ses_desktop_test", "title":"Saved conversation"},
            "messages": [{"id":"msg_desktop_test", "type":"user", "text":"Restored test message."}]
        }))
        .unwrap(),
    )
    .unwrap();
    // No supervisor or provider is launched; the test drives the queue transitions itself.
    unsafe { std::env::set_var("ASSCODE_DESKTOP_NO_AUTOSTART", "1") };
    // Settings this test saves (global instructions) go to a private config folder, never the owner's.
    let config_home = sandbox.path().join("config");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &config_home) };
    // A Usage Meter of the test's own: opening the window and Refresh must both ask it for a new reading.
    let meter = sandbox.path().join("runtime/usage-meter");
    fs::create_dir_all(&meter).unwrap();
    fs::write(meter.join("state.json"), "{}").unwrap();
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", sandbox.path().join("runtime")) };
    let asked = meter.join("refresh");
    let root = sandbox.path().join("briefs");
    fs::create_dir_all(root.join(".handoffs")).unwrap();
    fs::create_dir_all(root.join("normal")).unwrap();
    fs::write(root.join("normal/Brief.md"), "# GTK brief\nbrief body").unwrap();
    fs::write(
        root.join(".handoffs/ledger.json"),
        serde_json::to_vec(
            &json!({"version": 1, "entries": [{"file": "normal/Brief.md", "title": "GTK brief", "status": "open",
            "archived": null, "evidence": [root.join("normal/notes.txt"), root.join("normal/Review.html")]}]}),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join("normal/Review.html"), "<html><body>review</body></html>").unwrap();
    fs::create_dir_all(&store).unwrap();
    std::os::unix::fs::PermissionsExt::set_mode(&mut fs::metadata(&store).unwrap().permissions(), 0o700);
    fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let project = sandbox.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let policy_file = sandbox.path().join("project-policy.toml");
    fs::write(&policy_file, format!("version = 1\nworkspace = {project:?}\nprotected = []\n[commands]\n")).unwrap();
    fs::write(
        store.join("desktop-settings.json"),
        serde_json::to_vec(&json!({"handoff_roots":[root], "policy": policy_file})).unwrap(),
    )
    .unwrap();
    let approval = Approvals::open(&store, true)
        .unwrap()
        .add("fixture-policy", "inspect logs", r#"{"program":"/usr/bin/cat","args":["receipt"]}"#)
        .unwrap();
    let app = gtk::Application::new(Some("org.asscode.Desktop.Test"), gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    open(&app, store.clone(), None).unwrap();
    let window = app.active_window().unwrap();
    let root = window.clone().upcast::<gtk::Widget>();
    let notice = widget::<gtk::Label>(&root, "notice");
    let detail = widget::<gtk::TextView>(&root, "record-detail");
    let records = widget::<gtk::ListBox>(&root, "records");
    Story { sandbox, config_home, store, window, root, export, project, asked, approval, notice, detail, records }
}

/// The rail's logo is a picture built into the program, never an icon-theme lookup (a stale icon cache once left
/// it blank).
pub(super) fn work_in_progress(story: &Story) {
    let Story { store, window, root, .. } = story;
    let logo = widget::<gtk::Image>(root, "rail-logo");
    assert!(logo.paintable().is_some_and(|picture| picture.intrinsic_width() > 0), "the rail shows the built-in logo");
    // While a chat answer (or a job) runs, a moving bar shows in the toolbar; it goes away when the work ends.
    {
        let working = widget::<gtk::Spinner>(root, "working");
        assert!(!working.is_visible(), "no bar while nothing runs");
        let chat = asscode_core::chat::create(store, asscode_providers::Provider::Ollama, None, None).unwrap();
        let running = store.join("chats").join(&chat.id).join("running");
        fs::write(&running, std::process::id().to_string()).unwrap();
        wait_for(|| working.is_visible());
        assert_eq!(working.tooltip_text().as_deref(), Some("1 chat answer in progress"));
        if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_WORKING") {
            let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
            let shown = std::time::Instant::now();
            wait_for(|| shown.elapsed() > Duration::from_millis(600));
            wait_for(|| capture_view(&app_window, &app_window, std::path::Path::new(&path)).is_ok());
        }
        fs::remove_file(&running).unwrap();
        wait_for(|| !working.is_visible());
        asscode_core::chat::delete(store, &chat.id).unwrap();
    }
}

/// The usage page, and back to the queue.
pub(super) fn usage_page(story: &Story) {
    let Story { window, root, detail, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-10").set_active(true);
    wait_for(|| {
        let text = edit_text(detail);
        text.contains("Claude") && text.contains("OpenAI") && text.contains("Reserve")
    });
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_USAGE") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        wait_for(|| capture_view(&app_window, &app_window, std::path::Path::new(&path)).is_ok());
    }
    widget::<gtk::ToggleButton>(root, "nav-0").set_active(true);
    wait_for(|| !edit_text(detail).contains("Reserve"));
}

/// A new job: only working providers are offered, and it is queued as written.
pub(super) fn queue_a_job(story: &Story) {
    let Story { store, window, root, project, notice, .. } = story;
    wait_for(|| {
        widget::<gtk::Label>(root, "provider-summary").text().starts_with("Providers:")
            || widget::<gtk::Label>(root, "provider-summary").text().starts_with("No model provider")
    });
    widget::<gtk::Button>(root, "new-job").emit_clicked();
    let provider = widget::<gtk::DropDown>(root, "provider");
    let working = widget::<gtk::Label>(root, "provider-summary")
        .text()
        .trim_start_matches("Providers:")
        .split(',')
        .filter(|name| !name.trim().is_empty())
        .count();
    assert!(working >= 1, "at least one provider works on this machine");
    assert_eq!(
        provider.model().unwrap().n_items() as usize,
        working + 1,
        "placeholder plus every working provider, nothing else"
    );
    assert_eq!(provider.selected(), 0, "no provider is picked for the user");
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_PROVIDERS") {
        provider.emit_by_name::<()>("activate", &[]);
        let popover: std::cell::RefCell<Option<gtk::Popover>> = Default::default();
        wait_for(|| {
            let mut child = provider.first_child();
            while let Some(widget) = child {
                if let Ok(found) = widget.clone().downcast::<gtk::Popover>() {
                    *popover.borrow_mut() = Some(found);
                }
                child = widget.next_sibling();
            }
            popover.borrow().as_ref().is_some_and(|popover| popover.is_visible() && popover.width() > 0)
        });
        let popover = popover.take().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&popover, &popover, &path).is_ok());
        let composer = path.with_file_name("composer.png");
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        wait_for(|| capture_view(&app_window, &child, &composer).is_ok());
        popover.popdown();
    }
    // With a policy open, the tools box names the workspace folder and remembers the owner's choice.
    let tools_box = widget::<gtk::CheckButton>(root, "use-tools");
    wait_for(|| {
        tools_box.is_sensitive()
            && tools_box
                .label()
                .is_some_and(|text| text.contains(&project.canonicalize().unwrap().display().to_string()))
    });
    assert!(tools_box.is_active(), "tools are on by default when a policy is open");
    let saved = |off: bool| {
        fs::read_to_string(store.join("desktop-settings.json")).is_ok_and(|text| {
            serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|settings| settings["tools_off"] == off)
        })
    };
    tools_box.set_active(false);
    wait_for(|| saved(true));
    tools_box.set_active(true);
    wait_for(|| saved(false));
    let submit = widget::<gtk::Button>(root, "submit-job");
    assert_eq!(submit.label().unwrap(), "Choose a provider first");
    submit.emit_clicked();
    wait_for(|| notice.text().contains("Choose a provider"));
    // ...and that click opened the provider list.
    let open_list = || {
        let mut child = provider.first_child();
        while let Some(widget) = child {
            if widget.is::<gtk::Popover>() && widget.is_visible() {
                return true;
            }
            child = widget.next_sibling();
        }
        false
    };
    wait_for(open_list);
    let list = {
        let mut child = provider.first_child();
        let mut found = None;
        while let Some(widget) = child {
            if let Ok(popover) = widget.clone().downcast::<gtk::Popover>() {
                found = Some(popover);
            }
            child = widget.next_sibling();
        }
        found.unwrap()
    };
    list.popdown();
    // Pick the first usable provider; the button then names it.
    let usable = (1..4).find(|&index| {
        provider.set_selected(index);
        submit.label().is_some_and(|label| label.starts_with("Queue with"))
    });
    assert!(usable.is_some(), "no provider is usable on this machine");
    widget::<gtk::Entry>(root, "job-title").set_text("GTK queue fixture");
    widget::<gtk::TextView>(root, "job-input").buffer().set_text("Answer with a small synthetic string.");
    widget::<gtk::Button>(root, "submit-job").emit_clicked();
    wait_for(|| notice.text().contains("Task queued"));
    let tasks = Queue::open(store, false).unwrap().list(false).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "GTK queue fixture");
    assert_eq!(tasks[0].state, "queued");
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF") {
        let window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let path = PathBuf::from(path).with_file_name("queue.png");
        wait_for(|| capture_view(&window, &child, &path).is_ok());
    }
}

/// Model a live worker in this private store. The UI must target its attempt,
/// then hide steering once the worker stops accepting input.
pub(super) fn correct_a_running_job(story: &Story) {
    let Story { store, root, asked, detail, .. } = story;
    {
        let lock = fs::File::create(store.join("supervisor.lock")).unwrap();
        lock.lock().unwrap();
        let mut queue = Queue::open(store, true).unwrap();
        let claim = queue.claim(false).unwrap().unwrap();
        let attempt = store.join("attempts").join(claim.attempt.to_string());
        fs::create_dir_all(&attempt).unwrap();
        fs::write(attempt.join("task"), &claim.key).unwrap();
        fs::write(attempt.join("step"), claim.step_index.to_string()).unwrap();
        queue.started(&claim.key, std::process::id()).unwrap();
        let steer = widget::<gtk::Button>(root, "steer-job");
        let reason = widget::<gtk::Entry>(root, "reason");
        wait_for(|| asked.is_file());
        fs::remove_file(asked).unwrap();
        widget::<gtk::Button>(root, "refresh").emit_clicked();
        wait_for(|| asked.is_file());
        wait_for(|| steer.is_visible() && gtk::prelude::WidgetExt::is_visible(&reason));
        reason.set_text("Preserve the original file");
        steer.emit_clicked();
        wait_for(|| edit_text(detail).contains("Correction pending"));
        assert_eq!(asscode_mcp::updates::history(&attempt), ["Preserve the original file"]);
        asscode_mcp::updates::close_job(&attempt).unwrap();
        wait_for(|| !steer.is_visible());
        queue.finish(&claim.key, asscode_core::queue::Outcome::Blocked, None).unwrap();
        queue.change(&claim.key, "resume", "Retry the fixture").unwrap();
    }
}

/// A command and a rule change wait for the owner, and Allow does exactly what was shown.
pub(super) fn approvals(story: &Story) {
    let Story { sandbox, store, root, project, approval, notice, detail, records, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-2").set_active(true);
    wait_for(|| records.row_at_index(0).is_some_and(|row| row.widget_name() == approval.to_string()));
    records.select_row(records.row_at_index(0).as_ref());
    wait_for(|| edit_text(detail).contains("/usr/bin/cat"));
    widget::<gtk::Entry>(root, "reason").set_text("Tested exact sandbox command");
    widget::<gtk::Button>(root, "allow-command").emit_clicked();
    wait_for(|| notice.text().contains("One-use approval recorded"));
    assert_eq!(Approvals::open(store, false).unwrap().list().unwrap()[0].state, "allowed");
    // A model's proposed rule change waits on the same page: its diff is shown, Allow applies it.
    let rules = project.join("AGENTS.md");
    fs::write(&rules, "- Use 4 spaces.\n").unwrap();
    let proposal = asscode_mcp::rule_changes::propose(
        store,
        &rules,
        "AGENTS.md",
        Some(b"- Use 4 spaces.\n"),
        b"- Use tabs.\n",
        &sandbox.path().join("rule-undo"),
        std::path::Path::new("AGENTS.md"),
    )
    .unwrap();
    let rule_key = format!("rule:{proposal}");
    widget::<gtk::ToggleButton>(root, "nav-1").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-2").set_active(true);
    wait_for(|| records.row_at_index(0).is_some_and(|row| row.widget_name() == rule_key.as_str()));
    records.select_row(records.row_at_index(0).as_ref());
    wait_for(|| edit_text(detail).contains("+- Use tabs.") && edit_text(detail).contains("-- Use 4 spaces."));
    assert_eq!(fs::read_to_string(&rules).unwrap(), "- Use 4 spaces.\n", "nothing changes before Allow");
    widget::<gtk::Button>(root, "allow-command").emit_clicked();
    wait_for(|| notice.text().contains("changed as proposed"));
    assert_eq!(fs::read_to_string(&rules).unwrap(), "- Use tabs.\n");
    assert!(asscode_mcp::rule_changes::pending(store).is_empty());
    fs::remove_file(&rules).unwrap();
}

/// Handoffs: nothing is listed until a priority folder is chosen; then its briefs are.
pub(super) fn handoffs(story: &Story) {
    let Story { sandbox, store, window, root, export, notice, detail, records, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-1").set_active(true);
    let row_named =
        |name: &str| (0..20).filter_map(|i| records.row_at_index(i)).find(|row| row.widget_name().ends_with(name));
    wait_for(|| edit_text(detail).contains("high, normal or low priority"));
    assert!(records.row_at_index(0).is_none());
    // The switch takes at once, says what is missing, and is not flipped back by an older view.
    let auto = widget::<gtk::Switch>(root, "auto-assign");
    let status = widget::<gtk::Label>(root, "auto-status");
    assert!(!auto.is_active() && status.text().starts_with("Off."));
    auto.set_active(true);
    wait_for(|| status.text().contains("choose at least one priority folder"));
    let settle = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < settle {
        glib::MainContext::default().iteration(false);
        assert!(auto.is_active(), "the switch went back by itself");
    }
    auto.set_active(false);
    auto.set_active(true);
    auto.set_active(false);
    wait_for(|| status.text().starts_with("Off."));
    assert!(!auto.is_active());
    // The folder dialog cannot be driven here, so the choice goes into the settings the way it is saved.
    crate::ui::act_for_test(Action::PriorityFolder {
        level: 1,
        folder: Some(sandbox.path().join("briefs/normal").display().to_string()),
    });
    wait_for(|| row_named("/Brief.md").is_some());
    assert!(widget::<gtk::Label>(root, "priority-folder-1").text().ends_with("briefs/normal"));
    wait_for(|| status.text().contains("0 high, 1 normal, 0 low"));
    // The model for automatic work: the plan with the most left, or the owner's choice, which stays chosen.
    let model = widget::<gtk::DropDown>(root, "auto-model");
    let chosen = || model.selected_item().and_downcast::<gtk::StringObject>().unwrap().string().to_string();
    assert!(chosen().starts_with("Automatic"));
    if model.model().unwrap().n_items() > 1 {
        model.set_selected(1);
        let wanted = chosen();
        wait_for(|| notice.text().starts_with("Automatic work uses"));
        let settle = Instant::now() + Duration::from_millis(800);
        wait_for(|| Instant::now() > settle);
        assert_eq!(chosen(), wanted);
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(store.join("desktop-settings.json")).unwrap()).unwrap();
        assert!(wanted.ends_with(saved["auto_model"][1].as_str().unwrap()), "{saved}");
        model.set_selected(0);
        wait_for(|| notice.text().contains("most left"));
    }
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_HANDOFFS") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let shown = Instant::now();
        wait_for(|| shown.elapsed() > Duration::from_millis(600));
        wait_for(|| capture_view(&app_window, &app_window, std::path::Path::new(&path)).is_ok());
    }
    records.select_row(row_named("/Brief.md").as_ref());
    // The brief has a review page in the ledger: one click opens it in the browser.
    wait_for(|| widget::<gtk::Button>(root, "open-review").is_visible());
    let tip = widget::<gtk::Button>(root, "open-review").tooltip_text().unwrap_or_default();
    assert!(tip.contains("normal/Review.html"), "{tip}");
    wait_for(|| edit_text(detail).contains("brief body"));
    let key = asscode_store::handoffs::Handoffs::open(store, false).unwrap().list().unwrap();
    let key = serde_json::to_value(&key).unwrap()[0]["key"].as_str().unwrap().to_owned();
    asscode_store::sessions::Store::open(store, true)
        .unwrap()
        .capture(&key, asscode_store::sessions::read_export(fs::File::open(export).unwrap()).unwrap())
        .unwrap();
    widget::<gtk::Button>(root, "refresh").emit_clicked();
    let checkpoint = widget::<gtk::DropDown>(root, "checkpoint");
    wait_for(|| checkpoint.model().unwrap().n_items() == 1);
    widget::<gtk::Button>(root, "open-checkpoint").emit_clicked();
    wait_for(|| edit_text(detail).contains("Restored test message."));

    // Queue the brief from the Handoffs page: the composer is filled from it and the task is linked.
    records.select_row(row_named("/Brief.md").as_ref());
    wait_for(|| widget::<gtk::Button>(root, "queue-brief").is_visible());
    widget::<gtk::Button>(root, "queue-brief").emit_clicked();
    assert_eq!(widget::<gtk::Entry>(root, "job-title").text(), "Brief");
    // A queued brief is worked on by default; "Plan only" switches the instruction to a plan, and back.
    let job_input = widget::<gtk::TextView>(root, "job-input");
    let plan_only = widget::<gtk::CheckButton>(root, "plan-only");
    assert!(plan_only.is_visible() && !plan_only.is_active(), "Plan only is offered and off by default");
    assert!(edit_text(&job_input).starts_with("Do the work in the handoff brief"), "{}", edit_text(&job_input));
    assert!(edit_text(&job_input).contains("brief body"), "the brief's text follows the instruction");
    plan_only.set_active(true);
    assert!(edit_text(&job_input).contains("write a concrete plan") && edit_text(&job_input).contains("brief body"));
    plan_only.set_active(false);
    assert!(edit_text(&job_input).starts_with("Do the work in the handoff brief"));
    assert!(widget::<gtk::Label>(root, "linked-brief").text().contains("Brief.md"));
    widget::<gtk::Button>(root, "submit-job").emit_clicked();
    wait_for(|| notice.text().contains("Task queued"));
    let linked = Queue::open(store, false).unwrap().list(false).unwrap();
    assert!(linked.iter().any(|task| task.title == "Brief" && task.handoff_key.as_deref() == Some(key.as_str())));
    // It switched to the Work queue, which lists active tasks only.
    wait_for(|| widget::<gtk::ToggleButton>(root, "nav-0").is_active() && records.row_at_index(1).is_some());

    assert!(window.child().unwrap().is::<gtk::Box>());
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&window, &child, &path).is_ok());
    }
}

/// The side panel is a permanent narrow icon rail: it is never folded away, and each item names itself on hover.
pub(super) fn rail(story: &Story) {
    let Story { store, window, root, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-8").set_active(true);
    wait_for(|| widget::<gtk::ToggleButton>(root, "nav-0").is_mapped());
    assert_eq!(widget::<gtk::ToggleButton>(root, &format!("nav-{PAGE_CHAT}")).tooltip_text().unwrap().as_str(), "Chat");
    assert_eq!(
        widget::<gtk::ToggleButton>(root, &format!("nav-{PAGE_SETTINGS}")).tooltip_text().unwrap().as_str(),
        "Settings"
    );
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_UNFOLDED") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &app_window, &path).is_ok());
    }
    window.close();
    assert!(!asscode_core::supervisor::online(store).unwrap());
}
