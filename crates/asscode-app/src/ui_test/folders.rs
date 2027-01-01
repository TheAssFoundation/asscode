//! The Folders and GitHub pages.
use super::{operator::Story, *};

/// The Folders page: no policy text, just folders. Two folders are added (as the folder picker would), one made
/// read-only and one removed; the managed policy follows every step and the app keeps using it.
pub(super) fn folders(story: &Story) {
    let Story { sandbox, store, window, root, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-3").set_active(true);
    wait_for(|| widget::<gtk::Button>(root, "add-folder").is_mapped());
    let places = crate::folders::Places::from_env().unwrap();
    let (games, notes) = (sandbox.path().join("Folders/Games"), sandbox.path().join("Folders/Notes"));
    for folder in [&games, &notes] {
        fs::create_dir_all(folder).unwrap();
    }
    let before = crate::folders::list(&places).unwrap().len();
    crate::folders::add(&places, &games).unwrap();
    crate::folders::add(&places, &notes).unwrap();
    // Leaving the page and coming back shows the file as it is now.
    widget::<gtk::ToggleButton>(root, "nav-8").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-3").set_active(true);
    let last = before + 1;
    wait_for(|| {
        let rows = widget::<gtk::ListBox>(root, "folders-list");
        rows.observe_children().n_items() as usize == before + 2
    });
    let read_only = widget::<gtk::CheckButton>(root, &format!("folder-read-only-{last}"));
    read_only.set_active(true);
    wait_for(|| {
        crate::folders::list(&places)
            .unwrap()
            .iter()
            .any(|folder| folder.read_only && folder.path == notes.canonicalize().unwrap())
    });
    assert!(
        !widget::<gtk::ToggleButton>(root, "nav-9").is_active()
            && widget::<gtk::ToggleButton>(root, "nav-3").is_active()
    );
    wait_for(|| widget::<gtk::Label>(root, "page-summary").text().starts_with("The folders models may work in"));
    // Check access: a window says what models cannot reach in these folders and why. A file's hard links are never a
    // reason (a shared folder is shared whole); a symbolic link that leads outside the folders is named with its target.
    fs::write(games.join("Editor"), "engine").unwrap();
    fs::hard_link(games.join("Editor"), sandbox.path().join("profiler-cache-copy")).unwrap();
    std::os::unix::fs::symlink(sandbox.path().join("store"), games.join("leaves")).unwrap();
    widget::<gtk::Button>(root, "check-folder-access").emit_clicked();
    let snapshot = || {
        let top = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|top| top.downcast::<gtk::Window>().ok())
            .find(|top| top.title().is_some_and(|title| title == "Folder access snapshot"))?;
        let buffer = widget::<gtk::TextView>(top.upcast_ref(), "folder-access-report").buffer();
        Some((top, buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()))
    };
    wait_for(|| snapshot().is_some_and(|(_, text)| text.starts_with("Shared folders •")));
    let (top, text) = snapshot().unwrap();
    assert!(
        text.contains("however it is linked")
            && !text.contains("Editor")
            && text.contains("lead outside the shared folders • 1")
            && text.contains("leaves -> ")
            && text.contains("Unreal guard"),
        "{text}"
    );
    top.close();
    fs::remove_file(games.join("leaves")).unwrap();
    fs::remove_file(games.join("Editor")).unwrap();
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_FOLDERS") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &app_window, &path).is_ok());
    }
    github(story, &games);
    let (profile, _) = asscode_policy::profile::Profile::load(&places.policy).unwrap();
    assert!(
        profile.folders.contains(&games.canonicalize().unwrap())
            && profile.protected.contains(&notes.canonicalize().unwrap())
    );
    widget::<gtk::Button>(root, &format!("folder-remove-{last}")).emit_clicked();
    wait_for(|| crate::folders::list(&places).unwrap().len() == before + 1);
    wait_for(|| widget::<gtk::Label>(root, "notice").text().contains("Removed"));
    // The rest of the app uses the managed policy (the policy it had moved over on start).
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(store.join("desktop-settings.json")).unwrap()).unwrap();
    assert_eq!(settings["policy"].as_str(), places.policy.to_str());
}

/// GitHub: a stand-in for gh answers, and the repository's own git settings lead github.com to a local folder.
fn github(story: &Story, games: &std::path::Path) {
    let Story { sandbox, window, root, notice, .. } = story;
    let run = |dir: &std::path::Path, script: &str| {
        let done = std::process::Command::new("sh").arg("-ec").arg(script).current_dir(dir).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    };
    let (bin, app) = (sandbox.path().join("bin"), games.join("app"));
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join("gh"),
        "#!/bin/sh\ncase \"$*\" in\n*' user') echo '{\"login\":\"me\"}';;\n\
         *issues?state*) echo '[{\"number\":7,\"title\":\"Crash on start\",\"user\":{\"login\":\"ann\"},\"body\":\"It crashes\"}]';;\n\
         */comments*) echo '[]';;\n\
         'auth login'*) echo '! First copy your one-time code: AB12-CD34' >&2; sleep 2; echo 'denied by the owner' >&2; exit 1;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("gh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    unsafe { std::env::set_var("PATH", format!("{}:{path}", bin.display())) };
    let hub = sandbox.path().join("hub");
    run(
        games,
        &format!(
            "git init -q --bare {hub}/me/app.git; git -c init.defaultBranch=main init -q app; cd app; \
             git remote add origin https://github.com/me/app.git; \
             git config url.file://{hub}/.insteadOf https://github.com/; echo hello > a.txt; git add a.txt; \
             git -c user.name=Me -c user.email=me@x commit -qm 'first change'",
            hub = hub.display()
        ),
    );
    widget::<gtk::ToggleButton>(root, "nav-11").set_active(true);
    let items = widget::<gtk::ListBox>(root, "github-items");
    let text = widget::<gtk::TextView>(root, "github-detail");
    wait_for(|| items.row_at_index(0).is_some());
    items.select_row(items.row_at_index(0).as_ref());
    let job = widget::<gtk::Button>(root, "github-job");
    wait_for(|| job.is_visible() && edit_text(&text).contains("It crashes"));
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_GITHUB") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let shown = Instant::now();
        wait_for(|| shown.elapsed() > Duration::from_millis(400));
        wait_for(|| capture_view(&app_window, &app_window, std::path::Path::new(&path)).is_ok());
    }
    job.emit_clicked();
    assert_eq!(widget::<gtk::Entry>(root, "job-title").text(), "#7 Crash on start");
    let prompt = edit_text(&widget::<gtk::TextView>(root, "job-input"));
    assert!(prompt.contains("It crashes") && prompt.contains("possibly by strangers"));
    // Prepare shows everything and sends nothing; the Push button that appears then is the approval.
    widget::<gtk::ToggleButton>(root, "nav-3").set_active(true);
    widget::<gtk::ToggleButton>(root, "nav-11").set_active(true);
    // While the page looks for repositories nothing can be pressed (a press then was once thrown away).
    let prepare = widget::<gtk::Button>(root, "github-prepare");
    assert!(!prepare.is_sensitive() && items.row_at_index(0).is_none());
    wait_for(|| prepare.is_sensitive());
    let push = widget::<gtk::Button>(root, "github-push");
    assert!(!push.is_visible());
    prepare.emit_clicked();
    wait_for(|| push.is_visible());
    assert_eq!(push.label().as_deref(), Some("Push 1 commit(s) to me/app · main"));
    assert!(edit_text(&text).contains("first change") && edit_text(&text).contains("+hello"));
    let tip = || run(&hub, "git --git-dir=me/app.git rev-parse --verify -q main || true");
    assert!(tip().is_empty(), "nothing is sent before Push");
    push.emit_clicked();
    push.emit_clicked();
    wait_for(|| notice.text().starts_with("Pushed 1 commit(s) to me/app · main"));
    assert_eq!(tip(), run(&app, "git rev-parse HEAD"));
    wait_for(|| widget::<gtk::Label>(root, "github-state").text().contains("already has every commit"));
    assert!(!push.is_visible());
    // Settings: who is signed in; a new sign-in shows its code, and one that fails says why.
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    let state = widget::<gtk::Label>(root, "github-login-state");
    wait_for(|| state.text() == "Signed in to GitHub as me.");
    widget::<gtk::Button>(root, "github-login").emit_clicked();
    wait_for(|| widget::<gtk::Entry>(root, "github-code").text() == "AB12-CD34");
    assert!(widget::<gtk::Button>(root, "github-open-page").is_visible());
    wait_for(|| state.text().contains("denied by the owner"));
    unsafe { std::env::set_var("PATH", path) };
    widget::<gtk::ToggleButton>(root, "nav-3").set_active(true);
}
