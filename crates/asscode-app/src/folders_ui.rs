//! The Folders page: the folders models may work in. Add folder… opens the normal folder picker; each folder can be
//! made read-only or removed. That is all there is to it: no policy files, no typed paths.
use crate::folders::{self, Places};
use gtk::{gio, prelude::*};
use std::{path::PathBuf, rc::Rc};

/// Set once the list builder exists, so its own buttons can refill it.
type Refill = Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>>;

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

/// `changed` is called with the managed policy after every change (None when no folders are left), so the rest of the
/// app opens it.
pub fn build(
    window: gtk::Window,
    notice: gtk::Label,
    store: PathBuf,
    changed: Rc<dyn Fn(Option<PathBuf>)>,
) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 10);
    for set in
        [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end]
    {
        set(&inner, 12);
    }
    inner.set_vexpand(true);
    root.append(&inner);
    inner.append(&label("Your folders", "detail-title"));
    inner.append(&label(
        "File tools and sandboxed commands work in these folders. Undo covers their applied changes. Settings controls \
         whether sandbox programs can use secret-looking files. Desktop commands and external MCP servers run outside \
         these folder rules and Undo.",
        "muted",
    ));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.set_widget_name("folders-list");
    inner.append(&list);
    let add = gtk::Button::with_label("Add folder…");
    add.set_widget_name("add-folder");
    add.add_css_class("suggested-action");
    add.set_halign(gtk::Align::Start);
    add.set_tooltip_text(Some("Choose a folder models may work in"));
    let actions = crate::fit::row(8);
    actions.append(&add);
    let check = gtk::Button::with_label("Check access");
    check.set_widget_name("check-folder-access");
    check.set_tooltip_text(Some(
        "What models cannot reach in your folders, and why: hidden names, links that lead outside them, the Unreal guard",
    ));
    actions.append(&check);
    inner.append(&actions);
    let parent = window.downgrade();
    check.connect_clicked(move |button| {
        let Some(parent) = parent.upgrade() else { return };
        let dialog = gtk::Window::builder()
            .title("Folder access snapshot")
            .transient_for(&parent)
            .destroy_with_parent(true)
            .default_width(840)
            .default_height(480)
            .build();
        let text = gtk::TextView::builder()
            .editable(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(16)
            .right_margin(16)
            .top_margin(16)
            .bottom_margin(16)
            .build();
        text.set_widget_name("folder-access-report");
        text.buffer().set_text("Checking shared folders…");
        dialog.set_child(Some(&gtk::ScrolledWindow::builder().child(&text).build()));
        dialog.present();
        button.set_sensitive(false);
        let button = button.clone();
        let store = store.clone();
        gtk::glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || -> anyhow::Result<String> {
                let places = Places::from_env()?;
                if !places.policy.exists() {
                    anyhow::bail!("Add a folder before checking access.");
                }
                let (profile, _) = asscode_policy::profile::Profile::load(&places.policy)?;
                let settings = asscode_store::settings::load(&store);
                asscode_mcp::access::report(&profile, &places.home, &settings).map_err(anyhow::Error::msg)
            })
            .await;
            button.set_sensitive(true);
            let report = match result {
                Ok(Ok(report)) => report,
                Ok(Err(error)) => format!("Access check failed. {error:#}"),
                Err(_) => "Access check stopped unexpectedly.".to_owned(),
            };
            text.buffer().set_text(&report);
        });
    });

    let places = Places::from_env();
    let refill: Refill = Rc::default();
    let report = {
        let notice = notice.clone();
        let changed = Rc::clone(&changed);
        let refill = Rc::clone(&refill);
        Rc::new(move |result: anyhow::Result<Option<PathBuf>>, done: String| {
            match result {
                Ok(policy) => {
                    changed(policy);
                    notice.set_text(&done);
                }
                Err(error) => notice.set_text(&format!("{error:#}")),
            }
            if let Some(refill) = refill.borrow().as_ref() {
                refill();
            }
        })
    };
    let fill: Rc<dyn Fn()> = {
        let list = list.clone();
        let places = places.as_ref().ok().cloned();
        let report = Rc::clone(&report);
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let Some(places) = places.clone() else {
                list.append(&label("Your home folder could not be found.", "muted"));
                return;
            };
            let folders = folders::list(&places).unwrap_or_default();
            if folders.is_empty() {
                let empty = label(
                    "No folders yet. Add the folders models may work in, for example your projects folder.",
                    "muted",
                );
                for set in [gtk::Label::set_margin_top, gtk::Label::set_margin_bottom, gtk::Label::set_margin_start] {
                    set(&empty, 10);
                }
                list.append(&empty);
            }
            for (index, folder) in folders.into_iter().enumerate() {
                let row = crate::fit::row(10);
                for set in [
                    gtk::Box::set_margin_top,
                    gtk::Box::set_margin_bottom,
                    gtk::Box::set_margin_start,
                    gtk::Box::set_margin_end,
                ] {
                    set(&row, 8);
                }
                let icon = gtk::Image::from_icon_name("folder-symbolic");
                row.append(&icon);
                let path = label(&folder.path.display().to_string(), "");
                path.set_hexpand(true);
                path.set_wrap(false);
                path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                path.set_tooltip_text(folder.path.to_str());
                row.append(&path);
                let read_only = gtk::CheckButton::with_label("Read only");
                read_only.set_widget_name(&format!("folder-read-only-{index}"));
                read_only.set_active(folder.read_only);
                read_only.set_tooltip_text(Some("Models may look at this folder but never change anything in it"));
                {
                    let places = places.clone();
                    let path = folder.path.clone();
                    let report = Rc::clone(&report);
                    read_only.connect_toggled(move |check| {
                        let on = check.is_active();
                        let result = folders::set_read_only(&places, &path, on).map(Some);
                        let done = format!(
                            "{} is {}.",
                            path.display(),
                            if on { "read-only for models now" } else { "writable for models again" }
                        );
                        report(result, done);
                    });
                }
                row.append(&read_only);
                let remove = gtk::Button::with_label("Remove");
                remove.set_widget_name(&format!("folder-remove-{index}"));
                remove.set_tooltip_text(Some("Models no longer see this folder (nothing in it is touched)"));
                {
                    let places = places.clone();
                    let path = folder.path.clone();
                    let report = Rc::clone(&report);
                    remove.connect_clicked(move |_| {
                        let result = folders::remove(&places, &path);
                        report(result, format!("Removed {} (nothing in it was touched).", path.display()));
                    });
                }
                row.append(&remove);
                list.append(&row);
            }
        })
    };
    *refill.borrow_mut() = Some(Rc::clone(&fill));
    fill();

    {
        let report = Rc::clone(&report);
        let places = places.ok();
        add.connect_clicked(move |_| {
            let Some(places) = places.clone() else { return };
            let report = Rc::clone(&report);
            let dialog = gtk::FileDialog::builder().title("Choose a folder models may work in").modal(true).build();
            dialog.select_folder(Some(&window), gio::Cancellable::NONE, move |result| {
                if let Ok(folder) = result
                    && let Some(path) = folder.path()
                {
                    let result = folders::add(&places, &path).map(Some);
                    report(result, format!("Added {}. New chats and jobs can work there.", path.display()));
                }
            });
        });
    }
    // Shown again (another window or the migration may have changed it): read it fresh.
    root.connect_map(move |_| fill());
    root
}

/// The window's side of the `open_path` tool: a folder may be opened when it is a real folder (not a symlink) inside
/// one of the owner's folders. Returns the folder to open.
pub fn openable(folder: &std::path::Path, places: &Places) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(folder.is_absolute(), "not an absolute path");
    let real = folder.canonicalize().map_err(|_| anyhow::anyhow!("that folder does not exist"))?;
    anyhow::ensure!(real == folder, "the path goes through a symbolic link");
    anyhow::ensure!(real.is_dir(), "not a folder");
    let (profile, _) = asscode_policy::profile::Profile::load(&places.policy)
        .map_err(|_| anyhow::anyhow!("no folders are set up in AssCode"))?;
    anyhow::ensure!(profile.contains(&real), "that folder is not one of the owner's folders");
    Ok(real)
}

/// Open the folders models asked to show (open_path), in the owner's file manager, from this window's own desktop
/// session. Checked again here; files are never opened, only folders.
pub fn watch_opens(store: PathBuf) {
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(600), move || {
        for request in asscode_store::opens::pending(&store) {
            let outcome = Places::from_env().and_then(|places| openable(&request.folder, &places)).and_then(|folder| {
                let uri = gio::File::for_path(&folder).uri();
                gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
                    .map_err(|error| anyhow::anyhow!("{error}"))
            });
            let _ = asscode_store::opens::finish(
                &store,
                &request.id,
                &match outcome {
                    Ok(()) => asscode_store::opens::Outcome { opened: true, error: String::new() },
                    Err(error) => asscode_store::opens::Outcome { opened: false, error: format!("{error:#}") },
                },
            );
        }
        gtk::glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_real_folders_inside_the_owners_folders_are_opened() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        let games = home.join("Games");
        std::fs::create_dir_all(games.join("Level")).unwrap();
        std::fs::create_dir_all(home.join("Private")).unwrap();
        std::fs::write(games.join("run.sh"), "#!/bin/sh\n").unwrap();
        std::os::unix::fs::symlink(home.join("Private"), games.join("link")).unwrap();
        let places = super::Places { home: home.clone(), policy: home.join(".config/asscode/policies/folders.toml") };
        crate::folders::add(&places, &games).unwrap();
        assert_eq!(super::openable(&games.join("Level"), &places).unwrap(), games.join("Level"));
        assert!(super::openable(&home.join("Private"), &places).is_err(), "not one of the folders");
        assert!(super::openable(&games.join("link"), &places).is_err(), "through a symlink");
        assert!(super::openable(&games.join("run.sh"), &places).is_err(), "files are never opened");
        assert!(super::openable(std::path::Path::new("Games"), &places).is_err(), "relative");
    }
}
