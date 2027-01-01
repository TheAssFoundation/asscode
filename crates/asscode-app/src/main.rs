mod announce;
mod backend;
mod chat_ui;
mod context_ui;
mod failures_ui;
mod fit;
mod folders;
mod folders_ui;
mod github_ui;
mod layout;
mod memory_ui;
mod notify;
mod questions_ui;
mod ring;
mod sign_in;
mod text_size;
mod ui;
mod widgets;

use anyhow::{Context, Result, bail, ensure};
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, env, path::PathBuf, rc::Rc};

const APP_ID: &str = "org.asscode.Desktop";
const APP_TITLE: &str = concat!("AssCode ", env!("CARGO_PKG_VERSION"));

fn main() {
    if let Err(error) = run() {
        eprintln!("AssCode Desktop: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mut uri = None;
    let mut store = None;
    let mut preview = None;
    while let Some(argument) = args.next() {
        if let Some(value) = argument.to_str()
            && let Some(r) = value.strip_prefix("asscode://evidence/")
        {
            ensure!(r.len() == 64 && r.bytes().all(|b| b.is_ascii_hexdigit()) && uri.is_none(), "Invalid report link");
            uri = Some(value.to_owned());
            continue;
        }
        if argument == "_provider" {
            let attempt = PathBuf::from(args.next().context("expected an attempt directory")?);
            let step = args.next().context("expected a provider step")?;
            let step = step.to_str().context("provider step is not UTF-8")?.to_owned();
            std::process::exit(asscode_core::supervisor::provider_worker(&attempt, &step));
        }
        if argument == "--chat-turn" {
            let store = PathBuf::from(args.next().context("expected a store after --chat-turn")?);
            let id = args.next().and_then(|id| id.into_string().ok()).context("expected a chat id")?;
            let turn: u32 = args
                .next()
                .and_then(|turn| turn.into_string().ok())
                .and_then(|turn| turn.parse().ok())
                .context("expected a turn number")?;
            std::process::exit(asscode_core::chat::turn_worker(&store, &id, turn));
        }
        if argument == "--supervise" {
            let path = PathBuf::from(args.next().context("expected a store after --supervise")?);
            ensure!(args.next().is_none(), "unexpected arguments after --supervise");
            // Desktop notifications for this store (only the owner's own store), alongside the supervisor.
            let watched = path.clone();
            std::thread::spawn(move || notify::watch(watched));
            return asscode_core::supervisor::serve(&path, 2, false);
        }
        if argument == "--version" {
            println!("{APP_TITLE}");
            return Ok(());
        }
        if argument == "--help" {
            println!("Usage: asscode-desktop [--version] [--store DIRECTORY] [--preview PNG]");
            return Ok(());
        }
        let value = PathBuf::from(args.next().context("missing desktop argument value")?);
        match argument.to_str() {
            Some("--store") => store = Some(value),
            Some("--preview") => preview = Some(value),
            _ => bail!("unknown desktop option; see --help"),
        }
    }
    let testing = store.is_some() || preview.is_some();
    let store = match store {
        Some(store) => store,
        None => glib::user_data_dir().join("asscode"),
    };
    let flags = if testing { gio::ApplicationFlags::NON_UNIQUE } else { gio::ApplicationFlags::empty() };
    if !testing && asscode_providers::Config::load().is_ok_and(|c| !c.local_only) {
        // The sidebar's plan-limit bars need a Usage Meter that queries plan limits.
        std::thread::spawn(asscode_providers::admission::ensure_meter);
    }
    let application = gtk::Application::new(Some(APP_ID), flags | gio::ApplicationFlags::HANDLES_OPEN);
    let startup_error = Rc::new(RefCell::new(None));
    let error_slot = Rc::clone(&startup_error);
    application.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        if let Err(error) = ui::open(app, store.clone(), preview.clone()) {
            *error_slot.borrow_mut() = Some(error);
            app.quit();
        }
    });
    application.connect_open(|app, files, _| {
        app.activate();
        if let [file] = files
            && let Some(reference) = file.uri().strip_prefix("asscode://evidence/")
            && let Some(action) = app.lookup_action("review")
        {
            action.activate(Some(&reference.to_variant()));
        }
    });
    let mut argv = vec!["asscode-desktop"];
    if let Some(uri) = uri.as_deref() {
        argv.push(uri);
    }
    let result = application.run_with_args(&argv);
    if let Some(error) = startup_error.borrow_mut().take() {
        return Err(error);
    }
    ensure!(result == glib::ExitCode::SUCCESS, "GTK exited with status {}", result.get());
    Ok(())
}
