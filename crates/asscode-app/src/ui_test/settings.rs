//! The Settings page: switches, instructions, messages and shared context.
use super::{operator::Story, *};

/// Settings: all off at first; a switch saves at once; a tool's question shows a dialog, and dismissing it
/// answers "no" without changing anything.
pub(super) fn switches(story: &Story) {
    let Story { store, window, root, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    let network = widget::<gtk::CheckButton>(root, "setting-network");
    let external = widget::<gtk::CheckButton>(root, "setting-external_mcp");
    let desktop = widget::<gtk::CheckButton>(root, "setting-desktop");
    let kvm = widget::<gtk::CheckButton>(root, "setting-kvm");
    let soft = widget::<gtk::CheckButton>(root, "setting-soft_secrets");
    assert!(!desktop.is_active() && !soft.is_active());
    assert!(!network.is_active() && !external.is_active());
    assert_eq!(asscode_store::settings::load(store), asscode_store::settings::Settings::default());
    assert!(!kvm.is_active());
    kvm.set_active(true);
    let settings = asscode_store::settings::load(store);
    assert!(settings.kvm && !settings.desktop && !settings.network && !settings.gpu);
    kvm.set_active(false);
    assert!(!asscode_store::settings::load(store).kvm);
    // The scratch folder: only a real folder is taken, and an empty box switches /scratch off again.
    let scratch = widget::<gtk::Entry>(root, "setting-scratch");
    let save_scratch = widget::<gtk::Button>(root, "save-scratch");
    assert_eq!(scratch.text(), "");
    scratch.set_text("not/a/full/path");
    save_scratch.emit_clicked();
    assert!(asscode_store::settings::load(store).scratch.is_none());
    let drive = tempfile::tempdir().unwrap();
    scratch.set_text(drive.path().to_str().unwrap());
    save_scratch.emit_clicked();
    assert_eq!(asscode_store::settings::load(store).scratch.as_deref(), Some(drive.path()));
    if let Some(path) = std::env::var_os("ASSCODE_SCRATCH_PROOF") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        scratch.grab_focus();
        wait_for(|| capture_view(&window, &child, &path).is_ok());
    }
    scratch.set_text("");
    save_scratch.emit_clicked();
    assert_eq!(asscode_store::settings::load(store), asscode_store::settings::Settings::default());
    network.set_active(true);
    assert!(asscode_store::settings::load(store).network);
    desktop.set_active(true);
    soft.set_active(true);
    let settings = asscode_store::settings::load(store);
    assert!(settings.desktop && settings.soft_secrets && settings.network && !settings.external_mcp);
    desktop.set_active(false);
    assert!(!asscode_store::settings::load(store).desktop && asscode_store::settings::load(store).soft_secrets);
    soft.set_active(false);
    let heading_line = || widget::<gtk::Label>(root, "page-summary").text().contains("All off by default");
    wait_for(heading_line);
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_SETTINGS") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
    network.set_active(false);
    assert!(!asscode_store::settings::load(store).network);
    let before = gtk::Window::list_toplevels().len();
    asscode_store::settings::request(store, "network", "cargo fetch").unwrap();
    wait_for(|| gtk::Window::list_toplevels().len() > before);
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .find(|candidate| candidate != &window.clone().downcast::<gtk::Window>().unwrap() && candidate.is_visible())
        .expect("the question dialog");
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_QUESTION") {
        let dialog_child = dialog.child().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| dialog_child.width() > 0 && capture_view(&dialog, &dialog_child, &path).is_ok());
    }
    dialog.close();
    wait_for(|| asscode_store::settings::pending(store).is_empty());
    assert!(!asscode_store::settings::load(store).network);
    // An old request from before Settings became the only desktop control must not reopen a prompt.
    asscode_store::settings::request(store, "desktop", "unreal-run status").unwrap();
    wait_for(|| asscode_store::settings::pending(store).is_empty());
    assert!(gtk::Window::list_toplevels().len() <= before);
    assert_eq!(asscode_store::settings::load(store), asscode_store::settings::Settings::default());
}

/// Settings: the session-log switch saves; global instructions save to the private config folder.
pub(super) fn web_and_instructions(story: &Story) {
    let Story { config_home, store, window, root, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    // Web search: off until switched on; a model's request for it shows the question, and dismissing it leaves it off.
    let web = widget::<gtk::CheckButton>(root, "setting-web");
    assert!(!web.is_active());
    assert!(!widget::<gtk::Label>(root, "web-search-state").text().is_empty());
    let before = gtk::Window::list_toplevels().len();
    asscode_store::settings::request(store, "web", "search: rust rayon").unwrap();
    wait_for(|| gtk::Window::list_toplevels().len() > before);
    let web_question = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .find(|candidate| {
            candidate != &window.clone().downcast::<gtk::Window>().unwrap()
                && candidate.is_visible()
                && candidate.widget_name() != "question-window"
        })
        .expect("the web question");
    web_question.close();
    wait_for(|| asscode_store::settings::pending(store).is_empty());
    assert!(!asscode_store::settings::load(store).web);
    web.set_active(true);
    assert!(asscode_store::settings::load(store).web);
    web.set_active(false);
    let logs = widget::<gtk::CheckButton>(root, "setting-session_logs");
    assert!(!logs.is_active());
    logs.set_active(true);
    assert!(asscode_store::settings::load(store).session_logs);
    // The box shows what is on disk when Settings opens (written elsewhere meanwhile).
    fs::create_dir_all(config_home.join("asscode")).unwrap();
    fs::write(config_home.join("asscode/AGENTS.md"), "Written outside the app.").unwrap();
    widget::<gtk::ToggleButton>(root, "nav-0").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    wait_for(|| {
        let buffer = widget::<gtk::TextView>(root, "global-instructions").buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) == "Written outside the app."
    });
    widget::<gtk::TextView>(root, "global-instructions").buffer().set_text("Answer briefly.");
    widget::<gtk::Button>(root, "save-instructions").emit_clicked();
    assert_eq!(fs::read_to_string(config_home.join("asscode/AGENTS.md")).unwrap(), "Answer briefly.");
}

/// tell_owner: nothing is shown or said while it is off; on, the words reach the notification (escaped) and the
/// speech program's input, never its options.
pub(super) fn messages(story: &Story) {
    let Story { sandbox, store, root, .. } = story;
    {
        use asscode_store::announcements::{request, take_outcome};
        let said = sandbox.path().join("said.txt");
        let bin = sandbox.path().join("speech");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("espeak-ng"), format!("#!/bin/sh\necho \"$@\" > {0}\ncat >> {0}\n", said.display()))
            .unwrap();
        fs::set_permissions(bin.join("espeak-ng"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let (path, shown) = (std::env::var("PATH").unwrap(), sandbox.path().join("shown.txt"));
        unsafe { std::env::set_var("PATH", format!("{}:{path}", bin.display())) };
        unsafe { std::env::set_var("ASSCODE_NOTIFY_LOG", &shown) };
        let outcome = |id: &str| {
            let got = std::cell::RefCell::new(None);
            wait_for(|| {
                *got.borrow_mut() = take_outcome(store, id);
                got.borrow().is_some()
            });
            got.into_inner().unwrap()
        };
        let off = outcome(&request(store, "too early", true).unwrap());
        assert!(!off.shown && !off.spoken && off.error.contains("switched this off"));
        assert!(!said.exists() && !shown.exists());
        widget::<gtk::CheckButton>(root, "setting-announce").set_active(true);
        assert!(asscode_store::settings::load(store).announce);
        let on = outcome(&request(store, "--version <b>done</b>", true).unwrap());
        assert!(on.shown && on.spoken && on.error.is_empty(), "{on:?}");
        assert_eq!(fs::read_to_string(&said).unwrap(), "--stdin\n--version <b>done</b>");
        assert_eq!(fs::read_to_string(&shown).unwrap(), "A model says\t--version &lt;b&gt;done&lt;/b&gt;\n");
        widget::<gtk::CheckButton>(root, "setting-announce").set_active(false);
        unsafe { std::env::set_var("PATH", path) };
        unsafe { std::env::remove_var("ASSCODE_NOTIFY_LOG") };
    }
}

/// Shared context: every source starts off; a switch saves at once and the row says what the folder holds.
pub(super) fn shared_context(story: &Story) {
    let Story { sandbox, store, window, root, .. } = story;
    let claude_home = sandbox.path().join("apps/.claude");
    fs::create_dir_all(claude_home.join("agents")).unwrap();
    fs::write(claude_home.join("CLAUDE.md"), "Claude app rule.").unwrap();
    fs::write(claude_home.join("agents/reviewer.md"), "Reviews").unwrap();
    for mut source in asscode_context::sources(store) {
        assert!(!source.enabled, "{} must start off", source.id);
        source.folder = sandbox.path().join("apps").join(source.rule().unwrap().folder);
        source.history_folder = None;
        asscode_context::save(store, &source).unwrap();
    }
    widget::<gtk::ToggleButton>(root, "nav-0").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    let state = |id: &str| widget::<gtk::Label>(root, &format!("context-state-{id}")).text().to_string();
    wait_for(|| state("claude-code").contains("1 instruction file, 1 memory or agent file"));
    assert!(state("codex").contains("does not exist"), "{}", state("codex"));
    widget::<gtk::CheckButton>(root, "context-claude-code").set_active(true);
    let on: Vec<String> = asscode_context::enabled(store).into_iter().map(|source| source.id).collect();
    assert_eq!(on, ["claude-code"]);
    wait_for(|| state("claude-code").contains("1 instruction file"));
    assert!(widget::<gtk::CheckButton>(root, "context-claude-code").is_active());
    // A folder of the owner's own: a pattern that leaves the folder is refused and what was typed stays.
    crate::context_ui::describe_for_test(
        window.upcast_ref::<gtk::Window>(),
        sandbox.path().join("apps"),
        store.clone(),
    );
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .find(|candidate| candidate.widget_name() == "context-dialog")
        .expect("the patterns dialog");
    widget::<gtk::Entry>(&dialog, "context-globs-memory").set_text("../*.md");
    widget::<gtk::Button>(&dialog, "context-share").emit_clicked();
    assert!(widget::<gtk::Label>(&dialog, "context-problem").text().contains("relative"));
    widget::<gtk::Entry>(&dialog, "context-globs-memory").set_text("**/*.md, notes/*.txt");
    widget::<gtk::Button>(&dialog, "context-share").emit_clicked();
    let own = asscode_context::enabled(store).into_iter().find(|source| source.id == "custom-apps").unwrap();
    assert_eq!(own.custom.unwrap().memory, ["**/*.md", "notes/*.txt"]);
    widget::<gtk::ToggleButton>(root, "nav-0").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_CONTEXT") {
        wait_for(|| state("custom-apps").contains("memory"));
        // Show the section itself: everything above it in Settings is left out of the picture.
        let rows = widget::<gtk::Box>(root, "context-sources").parent().unwrap();
        let mut above = rows.prev_sibling();
        let mut hidden = Vec::new();
        while let Some(one) = above {
            above = one.prev_sibling();
            one.set_visible(false);
            hidden.push(one);
        }
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        for _ in 0..20 {
            wait_for(|| true);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        wait_for(|| capture_view(&app_window, &child, &PathBuf::from(&path)).is_ok());
        hidden.iter().for_each(|one| one.set_visible(true));
    }
    widget::<gtk::Button>(root, "context-remove-custom-apps").emit_clicked();
    widget::<gtk::CheckButton>(root, "context-claude-code").set_active(false);
    assert!(asscode_context::enabled(store).is_empty());
    wait_for(|| !widget::<gtk::Label>(root, "codex-login-state").text().starts_with("Checking"));
    wait_for(|| !widget::<gtk::Label>(root, "claude-login-state").text().starts_with("Checking"));
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_SETTINGS2") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
}
