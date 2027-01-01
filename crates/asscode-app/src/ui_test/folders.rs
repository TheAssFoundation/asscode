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
