//! The Settings page, and the question when a tool call needs a setting that is off.
use super::{Desk, sign_ins};
use crate::widgets::*;
use anyhow::{Context, Result};
use gtk::{gio, glib, prelude::*};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

pub(super) struct Settings {
    pub(super) view: gtk::Box,
    /// Where the sign-ins start.
    pub(super) sign_ins: gtk::Label,
    /// Read the saved settings into the switches again.
    pub(super) show: Rc<dyn Fn()>,
}

/// Everything is off until the owner switches it on; read again whenever the page is shown.
pub(super) fn build(desk: &Desk) -> Settings {
    let settings_view = vertical(10);
    margins(&settings_view, 17);
    desk.add_page(&settings_view, "settings");
    settings_view.append(&label("Settings", "detail-title"));
    quit_shortcut(desk, &settings_view);
    text_size(desk, &settings_view);
    let show = switches(desk, &settings_view);
    store_path(desk, &settings_view);
    scratch_folder(desk, &settings_view);
    instructions(desk, &settings_view);
    settings_view.append(&crate::context_ui::build(desk.win.clone().upcast(), desk.notice.clone(), desk.store.clone()));
    sign_ins::web_search(desk, &settings_view);
    let hosted_login = asscode_providers::Config::load().is_ok_and(|config| !config.local_only);
    let sign_ins = sign_ins::claude(desk, &settings_view, hosted_login);
    settings_view.append(&crate::github_ui::sign_in());
    sign_ins::codex(desk, &settings_view, hosted_login);
    ask(desk, &show);
    Settings { view: settings_view, sign_ins, show }
}

fn quit_shortcut(desk: &Desk, settings_view: &gtk::Box) {
    let Desk { app, win, store, layout, notice, .. } = desk;
    use gtk::gdk::{Key, ModifierType as Mods};
    let default = (Key::q, Mods::CONTROL_MASK);
    let initial = layout.borrow().quit_shortcut.as_deref().and_then(gtk::accelerator_parse).unwrap_or(default);
    let row = horizontal(10);
    row.append(&gtk::Label::new(Some("Quit AssCode")));
    let current = gtk::ShortcutLabel::new(&gtk::accelerator_name(initial.0, initial.1));
    row.append(&current);
    let change = gtk::ToggleButton::with_label("Change shortcut");
    let reset = gtk::Button::with_label("Reset to Ctrl+Q");
    row.append(&change);
    row.append(&reset);
    settings_view.append(&row);
    let target = win.downgrade();
    let action = gio::SimpleAction::new("quit-asscode", None);
    action.connect_activate(move |_, _| {
        if let Some(window) = target.upgrade() {
            window.close();
        }
    });
    win.add_action(&action);
    let app = app.clone();
    let apply = move |key, mods| {
        let name = gtk::accelerator_name(key, mods);
        current.set_accelerator(&name);
        app.set_accels_for_action("win.quit-asscode", &[&name]);
    };
    apply(initial.0, initial.1);
    let layout = layout.clone();
    let store = store.clone();
    let notice = notice.clone();
    let save = Rc::new(move |key, mods| {
        let mut state = layout.borrow_mut();
        let previous = state.quit_shortcut.take();
        if (key, mods) != default {
            state.quit_shortcut = Some(gtk::accelerator_name(key, mods).to_string());
        }
        if let Err(error) = state.save(&store) {
            state.quit_shortcut = previous;
            show_notice(&notice, Err(error));
        } else {
            apply(key, mods);
        }
    });
    let restore = save.clone();
    reset.connect_clicked(move |_| restore(default.0, default.1));
    change.connect_toggled(|button| {
        button.set_label(if button.is_active() { "Press shortcut · Esc cancels" } else { "Change shortcut" });
    });
    let focus = gtk::EventControllerFocus::new();
    let button = change.downgrade();
    focus.connect_leave(move |_| {
        if let Some(b) = button.upgrade() {
            b.set_active(false);
        }
    });
    change.add_controller(focus);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, state| {
        if !change.is_active() {
            return glib::Propagation::Proceed;
        }
        let mods = state & gtk::accelerator_get_default_mod_mask();
        let key = key.to_lower();
        if key == Key::Escape {
            change.set_active(false);
        } else if mods.intersects(Mods::CONTROL_MASK | Mods::ALT_MASK | Mods::SUPER_MASK)
            && gtk::accelerator_valid(key, mods)
            && !matches!(key, Key::Return | Key::KP_Enter)
        {
            change.set_active(false);
            save(key, mods);
        } else {
            change.set_label("Use Ctrl, Alt or Super · Esc cancels");
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
}

fn text_size(desk: &Desk, settings_view: &gtk::Box) {
    let Desk { win, store, layout, notice, .. } = desk;
    use crate::text_size;
    let row = horizontal(10);
    row.append(&gtk::Label::new(Some("Text size")));
    let smaller = gtk::Button::with_label("A−");
    smaller.set_widget_name("text-smaller");
    smaller.set_tooltip_text(Some("Smaller text (Ctrl −)"));
    let shown = gtk::Label::new(None);
    shown.set_widget_name("text-size");
    shown.set_width_chars(5);
    let bigger = gtk::Button::with_label("A+");
    bigger.set_widget_name("text-bigger");
    bigger.set_tooltip_text(Some("Bigger text (Ctrl +)"));
    let reset = gtk::Button::with_label("Reset to 100 %");
    reset.set_widget_name("text-reset");
    for widget in [smaller.upcast_ref::<gtk::Widget>(), shown.upcast_ref(), bigger.upcast_ref(), reset.upcast_ref()] {
        row.append(widget);
    }
    settings_view.append(&row);
    settings_view.append(&label(
        "Makes all of AssCode's text bigger or smaller, on top of your desktop's font. Ctrl + and Ctrl − work \
         anywhere in the window; Ctrl 0 goes back to 100 %.",
        "muted",
    ));
    let current = Rc::new(std::cell::Cell::new(layout.borrow().text_size.unwrap_or(text_size::DEFAULT)));
    shown.set_label(&format!("{} %", current.get()));
    let set = {
        let layout = layout.clone();
        let store = store.clone();
        let notice = notice.clone();
        let current = current.clone();
        Rc::new(move |percent: u16| {
            let percent = text_size::clamp(percent);
            current.set(percent);
            text_size::apply(percent);
            shown.set_label(&format!("{percent} %"));
            let mut state = layout.borrow_mut();
            state.text_size = (percent != text_size::DEFAULT).then_some(percent);
            if let Err(error) = state.save(&store) {
                show_notice(&notice, Err(error));
            }
        })
    };
    let change = |bigger: bool| {
        let set = set.clone();
        let current = current.clone();
        move || set(text_size::step(current.get(), bigger))
    };
    let (up, down) = (change(true), change(false));
    bigger.connect_clicked(move |_| up());
    smaller.connect_clicked(move |_| down());
    let back = set.clone();
    reset.connect_clicked(move |_| back(text_size::DEFAULT));
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Global);
    type Run = Box<dyn Fn()>;
    let shortcuts: [(&str, Run); 3] = [
        ("<Control>plus|<Control>equal|<Control>KP_Add", Box::new(change(true))),
        ("<Control>minus|<Control>KP_Subtract", Box::new(change(false))),
        ("<Control>0|<Control>KP_0", Box::new(move || set(text_size::DEFAULT))),
    ];
    for (trigger, run) in shortcuts {
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(trigger),
            Some(gtk::CallbackAction::new(move |_, _| {
                run();
                glib::Propagation::Stop
            })),
        ));
    }
    win.add_controller(keys);
}

/// What models may do beyond the workspace. Returns what reads the saved settings into the switches.
fn switches(desk: &Desk, settings_view: &gtk::Box) -> Rc<dyn Fn()> {
    let Desk { store, notice, .. } = desk;
    settings_view.append(&label(
        "Everything starts off. Changes apply to new commands. A running command keeps the access it started with.",
        "muted",
    ));
    let toggles: Vec<(gtk::CheckButton, &str)> = [
        ("network", "Network for sandboxed bash commands",
         "Lets sandboxed commands reach the internet, for example to download packages (cargo fetch, pip, npm, git clone). \
          Outgoing only: they can never open a server. While it is off, AssCode asks you when a command needs it."),
        ("desktop", "Commands on my desktop",
         "Lets models request Bash outside the sandbox, for example to start Unreal through unreal-run. These commands \
          run as you, with your files, network, GPU and desktop session. Folder restrictions, hidden paths and Undo \
          do not apply. This setting stays on across restarts until you turn it off. Ordinary Bash stays sandboxed."),
        ("soft_secrets", "Let sandbox programs use secret-looking files",
         "File tools can list names such as .env but won’t show or edit their contents. Sandbox programs can read \
          these files and may print their contents in command output. Your hidden list still applies. When off, \
          secret-looking files are hidden from both."),
        ("external_mcp", "My own MCP servers (for example Unreal EngineWire)",
         "Gives the model the MCP servers listed under [mcp_servers] in the open policy, limited to the tools listed there. \
          They act outside AssCode's sandbox (for example in the Unreal editor), so AssCode cannot undo what they do."),
        ("web", "Web search and pages for models",
         "Lets models search the web and read public web pages (web_search, web_fetch) through a private SearXNG on this \
          machine. Pages on this computer or your home network are never fetched, and models are told web content is \
          untrusted. While it is off, AssCode asks you when a model needs it."),
        ("gpu", "GPU for sandboxed bash commands (Blender, Vulkan, renders, bakes)",
         "Lets sandboxed commands use the graphics card, for example to render in Blender, run a Vulkan tool or bake \
          textures. Commands then also see the system's hardware information (read-only). They share the GPU with \
          everything else on this computer, Unreal included."),
        ("kvm", "KVM for sandboxed guest boots",
         "Allows a VM job to use /dev/kvm for hardware virtualization. Only Bash calls requesting the VM profile \
          get the device. Builds and ordinary sandboxed commands don’t need it."),
        ("announce", "Let models notify me and speak",
         "Lets a model show you a short desktop notification and, when you asked for it, say it aloud (tell_owner; speech \
          needs espeak-ng). At most 3 a minute for each job or chat, always titled \"A model says\", while this window is \
          open. While it is off, AssCode asks you when a model wants to."),
        ("session_logs", "Keep SESSION.md and FILETREE.md up to date",
         "Models with tools keep two files in the workspace root current when they change files: SESSION.md (stage, what was \
          done, next steps) and FILETREE.md (the file tree with a line per file), so the next session can pick up from there."),
    ]
    .into_iter()
    .map(|(key, title, detail)| {
        let row = vertical(2);
        let switch = gtk::CheckButton::with_label(title);
        switch.set_widget_name(&format!("setting-{key}"));
        let explanation = label(detail, "muted");
        explanation.set_wrap(true);
        explanation.set_margin_start(28);
        row.append(&switch);
        row.append(&explanation);
        row.set_margin_top(6);
        settings_view.append(&row);
        (switch, key)
    })
    .collect();
    let loading_settings = Rc::new(Cell::new(false));
    let show_settings: Rc<dyn Fn()> = {
        let toggles = toggles.clone();
        let store = store.clone();
        let loading = Rc::clone(&loading_settings);
        Rc::new(move || {
            let current = asscode_store::settings::load(&store);
            loading.set(true);
            for (switch, key) in &toggles {
                switch.set_active(match *key {
                    "network" => current.network,
                    "desktop" => current.desktop,
                    "soft_secrets" => current.soft_secrets,
                    "session_logs" => current.session_logs,
                    "web" => current.web,
                    "gpu" => current.gpu,
                    "kvm" => current.kvm,
                    "announce" => current.announce,
                    "external_mcp" => current.external_mcp,
                    _ => unreachable!("unknown setting: {key}"),
                });
            }
            loading.set(false);
        })
    };
    show_settings();
    for (switch, key) in toggles.iter().cloned() {
        let store = store.clone();
        let notice = notice.clone();
        let loading = Rc::clone(&loading_settings);
        switch.connect_active_notify(move |switch| {
            if loading.get() {
                return;
            }
            let mut current = asscode_store::settings::load(&store);
            match key {
                "network" => current.network = switch.is_active(),
                "desktop" => current.desktop = switch.is_active(),
                "soft_secrets" => current.soft_secrets = switch.is_active(),
                "session_logs" => current.session_logs = switch.is_active(),
                "web" => current.web = switch.is_active(),
                "gpu" => current.gpu = switch.is_active(),
                "kvm" => current.kvm = switch.is_active(),
                "announce" => current.announce = switch.is_active(),
                "external_mcp" => current.external_mcp = switch.is_active(),
                _ => unreachable!("unknown setting: {key}"),
            }
            show_notice(&notice, asscode_store::settings::save(&store, &current).map(|()| "Settings saved.".into()));
        });
    }
    show_settings
}

fn store_path(desk: &Desk, settings_view: &gtk::Box) {
    let store = &desk.store;
    let row = horizontal(10);
    row.append(&gtk::Label::new(Some("Where AssCode keeps its data")));
    let path = label(&store.display().to_string(), "muted");
    path.set_widget_name("store-path");
    path.set_selectable(true);
    path.set_hexpand(true);
    let copy = gtk::Button::with_label("Copy");
    copy.set_widget_name("copy-store-path");
    copy.set_tooltip_text(Some("Copy this path"));
    let text = path.text();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&text);
        button.set_label("Copied");
        let again = button.clone();
        glib::timeout_add_local_once(Duration::from_millis(1500), move || again.set_label("Copy"));
    });
    row.append(&path);
    row.append(&copy);
    settings_view.append(&row);
}

/// A folder on a drive for what must outlive a restart: /scratch in every sandbox.
fn scratch_folder(desk: &Desk, settings_view: &gtk::Box) {
    let Desk { store, notice, .. } = desk;
    settings_view.append(&label("Scratch folder on a drive", "detail-title"));
    let scratch_note = label(
        "Sandboxed commands get their own folder in it at /scratch, for results and for builds under 1 GiB that must \
         outlive a restart (RAM does not). AssCode keeps its runs/ and logs/ under 50 GiB by removing the oldest first. \
         A folder with a file named KEEP in it stays and does not count. Empty: no /scratch.",
        "muted",
    );
    scratch_note.set_wrap(true);
    settings_view.append(&scratch_note);
    let scratch_row = horizontal(6);
    let scratch_entry = entry("/path/to/a/folder on a drive");
    scratch_entry.set_widget_name("setting-scratch");
    let save_scratch = gtk::Button::with_label("Save folder");
    save_scratch.set_widget_name("save-scratch");
    scratch_row.append(&scratch_entry);
    scratch_row.append(&save_scratch);
    settings_view.append(&scratch_row);
    {
        let (entry, place) = (scratch_entry.clone(), store.clone());
        let reload = move || {
            let current = asscode_store::settings::load(&place).scratch;
            entry.set_text(&current.map(|path| path.display().to_string()).unwrap_or_default());
        };
        reload();
        settings_view.connect_map(move |_| reload());
    }
    {
        let (entry, place, notice) = (scratch_entry.clone(), store.clone(), notice.clone());
        save_scratch.connect_clicked(move |_| {
            let text = entry.text();
            let text = text.trim();
            let result = (|| -> Result<String> {
                let mut current = asscode_store::settings::load(&place);
                current.scratch = if text.is_empty() {
                    None
                } else {
                    let path = PathBuf::from(text);
                    anyhow::ensure!(path.is_absolute() && path.is_dir(), "{text} is not a folder (give its full path)");
                    Some(path)
                };
                asscode_store::settings::save(&place, &current)?;
                Ok(if text.is_empty() {
                    "No scratch folder: sandboxes have no /scratch.".into()
                } else {
                    "Scratch folder saved; it applies from the next command.".into()
                })
            })();
            show_notice(&notice, result);
        });
    }
}

/// AssCode's own instructions for every model, in ~/.config/asscode/AGENTS.md.
fn instructions(desk: &Desk, settings_view: &gtk::Box) {
    let notice = &desk.notice;
    let instructions_path = asscode_store::settings::global_instructions_path();
    settings_view.append(&label("Instructions for every model", "detail-title"));
    let instructions_note = label(
        "Given to Claude, OpenAI and Ollama alike in every chat and job, before the project's own AGENTS.md and CLAUDE.md. \
         Saved as ~/.config/asscode/AGENTS.md.",
        "muted",
    );
    instructions_note.set_wrap(true);
    settings_view.append(&instructions_note);
    let (instructions_scroll, instructions_view) = editor(false);
    instructions_view.set_widget_name("global-instructions");
    instructions_scroll.set_min_content_height(120);
    instructions_scroll.set_vexpand(true);
    // Read the file whenever Settings is shown, so the box never holds an older copy that Save would write back.
    {
        let view = instructions_view.clone();
        let path = instructions_path.clone();
        let reload = move || {
            if let Some(path) = &path {
                view.buffer().set_text(&std::fs::read_to_string(path).unwrap_or_default());
            }
        };
        reload();
        settings_view.connect_map(move |_| reload());
    }
    settings_view.append(&instructions_scroll);
    let save_instructions = gtk::Button::with_label("Save instructions");
    save_instructions.set_widget_name("save-instructions");
    save_instructions.set_halign(gtk::Align::Start);
    settings_view.append(&save_instructions);
    {
        let notice = notice.clone();
        let view = instructions_view.clone();
        save_instructions.connect_clicked(move |_| {
            let text = edit_text(&view);
            let result = (|| -> Result<String> {
                let path = instructions_path.clone().context("no config folder")?;
                std::fs::create_dir_all(path.parent().context("bad path")?)?;
                let temporary = path.with_extension("md.new");
                std::fs::write(&temporary, text.as_bytes())?;
                std::fs::rename(&temporary, &path)?;
                Ok(if text.trim().is_empty() {
                    "Instructions cleared.".into()
                } else {
                    "Instructions saved; they apply from the next message.".into()
                })
            })();
            show_notice(&notice, result);
        });
    }
}

/// A tool call needed a setting that is off: ask the owner (one question at a time).
fn ask(desk: &Desk, show_settings: &Rc<dyn Fn()>) {
    let Desk { win, store, .. } = desk;
    let store = store.clone();
    let parent = win.clone();
    let asking = Rc::new(Cell::new(false));
    let show_settings = show_settings.clone();
    let weak = win.downgrade();
    glib::timeout_add_local(Duration::from_millis(700), move || {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        if asking.get() {
            return glib::ControlFlow::Continue;
        }
        let Some(request) = asscode_store::settings::pending(&store).into_iter().next() else {
            return glib::ControlFlow::Continue;
        };
        let web = request.setting == "web";
        let announce = request.setting == "announce";
        // Also dismiss old desktop requests left by an earlier build without changing the saved setting.
        if request.setting != "network" && !web && !announce {
            let _ = asscode_store::settings::answer(&store, &request.id);
            return glib::ControlFlow::Continue;
        }
        asking.set(true);
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(if web {
                "A model wants to use the web"
            } else if announce {
                "A model wants to tell you something"
            } else {
                "A command needs network access"
            })
            .detail(if web {
                format!(
                    "A model wants to search the web or read a web page, and web access is switched off:\n\n{}\n\nTurn \
                     web search and pages on for models? The model is waiting for your answer. You can switch it off \
                     again under Settings.",
                    request.reason
                )
            } else if announce {
                format!(
                    "A model wants to show you a notification, and maybe say it aloud:\n\n{}\n\nLet models do this from \
                     now on? The model is waiting for your answer. You can switch it off again under Settings.",
                    request.reason
                )
            } else {
                format!(
                    "A job's bash command seems to need the internet, and network is switched off:\n\n{}\n\nTurn network on \
                     for bash commands? The job is waiting for your answer. You can switch it off again under Settings.",
                    request.reason
                )
            })
            .buttons(if web {
                ["Keep it off", "Turn web on"]
            } else if announce {
                ["Keep it off", "Allow"]
            } else {
                ["Keep it off", "Turn network on"]
            })
            .cancel_button(0)
            .default_button(0)
            .build();
        let store = store.clone();
        let asking = Rc::clone(&asking);
        let show_settings = show_settings.clone();
        dialog.choose(Some(&parent), gio::Cancellable::NONE, move |choice| {
            if choice == Ok(1) && asscode_store::settings::is_pending(&store, &request.id) {
                let mut current = asscode_store::settings::load(&store);
                if web {
                    current.web = true
                } else if announce {
                    current.announce = true
                } else {
                    current.network = true
                }
                let _ = asscode_store::settings::save(&store, &current);
                show_settings();
            }
            let _ = asscode_store::settings::answer(&store, &request.id);
            asking.set(false);
        });
        glib::ControlFlow::Continue
    });
}
