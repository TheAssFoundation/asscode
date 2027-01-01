//! The Memory and Failures pages.
use super::{operator::Story, *};

/// Memory: notes of a workspace are listed, edited and deleted; the owner can add one.
pub(super) fn memory(story: &Story) {
    let Story { sandbox, store, window, root, .. } = story;
    let workspace = sandbox.path().join("game");
    fs::create_dir_all(&workspace).unwrap();
    asscode_store::memory::add(store, &workspace, "Build with make", "model").unwrap();
    widget::<gtk::ToggleButton>(root, "nav-9").set_active(true);
    let memory_pick = widget::<gtk::DropDown>(root, "memory-workspace");
    wait_for(|| memory_pick.model().is_some_and(|model| model.n_items() == 2));
    let game = (0..2)
        .find(|index| {
            memory_pick.model().unwrap().item(*index).and_downcast::<gtk::StringObject>().unwrap().string()
                == workspace.display().to_string()
        })
        .unwrap();
    memory_pick.set_selected(game);
    wait_for(|| widget::<gtk::Entry>(root, "memory-note").text() == "Build with make");
    widget::<gtk::Entry>(root, "memory-new").set_text("Ship on Fridays");
    widget::<gtk::Button>(root, "memory-add").emit_clicked();
    let notes = || {
        asscode_store::memory::load(store, &workspace)
            .notes
            .iter()
            .map(|note| (note.text.clone(), note.source.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        notes(),
        vec![
            ("Build with make".to_string(), "model".to_string()),
            ("Ship on Fridays".to_string(), "owner".to_string())
        ]
    );
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_MEMORY") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
}

/// Failures: what came up in several turns is listed, worst first; Fixed and Ignore take it away.
pub(super) fn failures(story: &Story) {
    let Story { sandbox, store, window, root, .. } = story;
    let workspace = sandbox.path().join("game");
    use asscode_store::failures;
    let lib = "error while loading shared libraries: libfoo.so.2: cannot open shared object file: No such file";
    for (error, turns) in [("bash: line 4: rg: command not found", 2), (lib, 4), ("error: happened once", 1)] {
        for turn in 0..turns {
            let (id, _) =
                failures::record(store, "bash", error, "foo --old", &workspace, &format!("turn {turn}")).unwrap();
            failures::worked(store, &id, "foo --new").unwrap();
        }
    }
    widget::<gtk::ToggleButton>(root, "nav-12").set_active(true);
    wait_for(|| widget::<gtk::Label>(root, "failure-error").text().contains("libfoo.so.2"));
    assert!(widget::<gtk::Label>(root, "failure-error").selection_bounds().is_none());
    assert!(!widget::<gtk::ToggleButton>(root, "nav-7").is_active());
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_FAILURES") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
    widget::<gtk::Button>(root, "failure-fixed").emit_clicked();
    wait_for(|| widget::<gtk::Label>(root, "failure-error").text().contains("rg: command not found"));
    assert_eq!(failures::load(store).len(), 2, "gone from the list");
    widget::<gtk::Button>(root, "failure-ignore").emit_clicked();
    wait_for(|| widget::<gtk::Label>(root, "failures-none").is_visible());
    assert_eq!(failures::load(store).iter().filter(|each| each.ignored).count(), 1);
}
