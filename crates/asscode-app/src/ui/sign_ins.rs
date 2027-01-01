//! Settings: web search, and signing in to Claude and Codex.
use super::Desk;
use crate::widgets::*;
use gtk::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc, sync::mpsc, thread, time::Duration};

/// SearXNG, installed separately (it is AGPL-3.0 and not part of AssCode), then the tools are proven.
pub(super) fn web_search(desk: &Desk, settings_view: &gtk::Box) {
    let refresh = &desk.refresh;
    settings_view.append(&label("Web search (SearXNG)", "detail-title"));
    let web_state = label("", "muted");
    web_state.set_widget_name("web-search-state");
    web_state.set_wrap(true);
    settings_view.append(&web_state);
    let web_setup = gtk::Button::with_label("Set up web search");
    web_setup.set_widget_name("web-search-setup");
    web_setup.set_halign(gtk::Align::Start);
    web_setup.set_tooltip_text(Some(
        "Installs SearXNG for this user (about 150 MB, no server, no open port) and checks the web tools",
    ));
    settings_view.append(&web_setup);
    let show_web_state: Rc<dyn Fn()> = {
        let web_state = web_state.clone();
        let web_setup = web_setup.clone();
        Rc::new(move || {
            let installed = asscode_mcp::web_helper().is_some();
            web_state.set_text(if installed {
                "SearXNG is installed for AssCode. Models can search the web when the setting above is on."
            } else {
                "Not set up yet. Set up web search installs SearXNG (free, runs only on this machine) for AssCode."
            });
            web_setup.set_label(if installed { "Update web search" } else { "Set up web search" });
        })
    };
    show_web_state();
    {
        let web_state = web_state.clone();
        let show_web_state = Rc::clone(&show_web_state);
        let refresh = refresh.clone();
        web_setup.connect_clicked(move |button| {
            button.set_sensitive(false);
            web_state.set_text("Installing SearXNG… this can take a few minutes.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, String>>();
            thread::spawn(move || {
                let install = std::process::Command::new("/usr/bin/bash")
                    .arg("-c")
                    .arg(include_str!("../../../../scripts/install-web-search.sh"))
                    .stdin(std::process::Stdio::null())
                    .output();
                let result = match install {
                    Ok(output) if output.status.success() => {
                        // Prove the web tools with this build before they are offered.
                        let _ = send.send(Ok("Installed. Checking the web tools…".into()));
                        match asscode_providers::asscode_exe().map(|exe| {
                            std::process::Command::new(exe).args(["qualify", "--live-web", "--json"]).output()
                        }) {
                            Some(Ok(checked)) => {
                                let summary: serde_json::Value =
                                    serde_json::from_slice(&checked.stdout).unwrap_or_default();
                                if summary["tools"]["web_search"] == true && summary["tools"]["web_fetch"] == true {
                                    Ok("Web search is set up and checked.".to_owned())
                                } else {
                                    Err(format!(
                                        "SearXNG is installed, but the web tools did not pass AssCode's check: {}",
                                        summary["failed_cases"]
                                    ))
                                }
                            }
                            _ => Err(
                                "SearXNG is installed, but the check could not run (is the asscode command installed?)"
                                    .into(),
                            ),
                        }
                    }
                    Ok(output) => Err(format!(
                        "The installation failed: {}",
                        String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("unknown error")
                    )),
                    Err(error) => Err(format!("The installation could not start: {error}")),
                };
                let _ = send.send(result.map(|text| format!("done:{text}")));
            });
            let (web_state, button, show_web_state, refresh) =
                (web_state.clone(), button.clone(), Rc::clone(&show_web_state), refresh.clone());
            glib::timeout_add_local(Duration::from_millis(300), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(text) if text.starts_with("done:") => {
                            button.set_sensitive(true);
                            show_web_state();
                            web_state.set_text(&format!("{} {}", text.trim_start_matches("done:"), web_state.text()));
                            refresh.emit_clicked();
                            return glib::ControlFlow::Break;
                        }
                        Ok(text) => web_state.set_text(&text),
                        Err(error) => {
                            button.set_sensitive(true);
                            web_state.set_text(&error);
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }
}

/// Claude Code's own sign-in (Claude plan); the page may show a code to paste back. Returns its heading.
pub(super) fn claude(desk: &Desk, settings_view: &gtk::Box, hosted_login: bool) -> gtk::Label {
    let refresh = &desk.refresh;
    let sign_ins = label("Claude sign-in", "detail-title");
    settings_view.append(&sign_ins);
    let claude_state = label("Checking…", "muted");
    claude_state.set_widget_name("claude-login-state");
    claude_state.set_wrap(true);
    settings_view.append(&claude_state);
    let claude_row = horizontal(6);
    let claude_login = gtk::Button::with_label("Log in to Claude");
    claude_login.set_widget_name("claude-login");
    claude_login.set_tooltip_text(Some(
        "Sign in to Claude Code with your Claude plan (Pro or Max). An API-key (Console) login is not used.",
    ));
    let claude_link = gtk::LinkButton::with_label("https://claude.ai", "Open the sign-in page");
    claude_link.set_visible(false);
    let claude_code = entry("Paste the code from the sign-in page here");
    claude_code.set_widget_name("claude-login-code");
    claude_code.set_hexpand(true);
    claude_code.set_visible(false);
    let claude_send = gtk::Button::with_label("Send code");
    claude_send.set_visible(false);
    for widget in [
        claude_login.upcast_ref::<gtk::Widget>(),
        claude_link.upcast_ref(),
        claude_code.upcast_ref(),
        claude_send.upcast_ref(),
    ] {
        claude_row.append(widget);
    }
    settings_view.append(&claude_row);
    let check_claude: Rc<dyn Fn()> = {
        let claude_state = claude_state.clone();
        Rc::new(move || {
            let (send, receive) = mpsc::channel();
            thread::spawn(move || {
                let _ = send.send(asscode_providers::claude_login_status());
            });
            let claude_state = claude_state.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || match receive.try_recv() {
                Ok(result) => {
                    claude_state.set_text(&match result {
                        Ok(text) => text,
                        Err(error) => format!("{error:#}. Press Log in to Claude to sign in with your Claude plan."),
                    });
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            });
        })
    };
    if hosted_login {
        check_claude();
    } else {
        claude_login.set_sensitive(false);
        claude_state.set_text("Claude login disabled by provider settings.");
    }
    let claude_input: Rc<RefCell<Option<std::process::ChildStdin>>> = Rc::default();
    {
        let claude_input = Rc::clone(&claude_input);
        let code_entry = claude_code.clone();
        let claude_state = claude_state.clone();
        let send_code = move || {
            let claude_code = &code_entry;
            let code = claude_code.text().trim().to_owned();
            if code.is_empty() {
                return;
            }
            if let Some(input) = claude_input.borrow_mut().as_mut() {
                use std::io::Write;
                let written = writeln!(input, "{code}").and_then(|()| input.flush());
                claude_state.set_text(if written.is_ok() {
                    "Code sent; finishing the sign-in…"
                } else {
                    "Could not send the code; start again."
                });
                claude_code.set_text("");
            }
        };
        let sending = send_code.clone();
        claude_send.connect_clicked(move |_| sending());
        claude_code.connect_activate(move |_| send_code());
    }
    {
        let (claude_state, claude_link, claude_code, claude_send) =
            (claude_state.clone(), claude_link.clone(), claude_code.clone(), claude_send.clone());
        let check_claude = Rc::clone(&check_claude);
        let claude_input = Rc::clone(&claude_input);
        let refresh = refresh.clone();
        claude_login.connect_clicked(move |button| {
            let mut child = match asscode_providers::claude_login() {
                Ok(child) => child,
                Err(error) => {
                    claude_state.set_text(&format!("{error:#}"));
                    return;
                }
            };
            *claude_input.borrow_mut() = child.stdin.take();
            button.set_sensitive(false);
            claude_state.set_text("Starting the Claude sign-in… finish it in your browser.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, bool>>();
            for stream in [child.stdout.take().map(|out| Box::new(out) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                let send = send.clone();
                thread::spawn(move || {
                    use std::io::Read;
                    // The code prompt has no line end, so read in chunks rather than lines.
                    let mut reader = stream;
                    let mut seen = String::new();
                    let mut buffer = [0u8; 4096];
                    while let Ok(count) = reader.read(&mut buffer) {
                        if count == 0 {
                            break;
                        }
                        seen.push_str(&String::from_utf8_lossy(&buffer[..count]));
                        if let Some(start) = seen.find("https://") {
                            let link: String = seen[start..].split_whitespace().next().unwrap_or_default().to_owned();
                            if seen[start..].contains(char::is_whitespace) {
                                let _ = send.send(Ok(link));
                                seen.clear();
                            }
                        }
                    }
                });
            }
            thread::spawn(move || {
                let finished = child.wait().is_ok_and(|status| status.success());
                let _ = send.send(Err(finished));
            });
            let (claude_state, claude_link, claude_code, claude_send, button) =
                (claude_state.clone(), claude_link.clone(), claude_code.clone(), claude_send.clone(), button.clone());
            let check_claude = Rc::clone(&check_claude);
            let claude_input = Rc::clone(&claude_input);
            let refresh = refresh.clone();
            glib::timeout_add_local(Duration::from_millis(200), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(link) => {
                            claude_link.set_uri(&link);
                            claude_link.set_visible(true);
                            claude_code.set_visible(true);
                            claude_send.set_visible(true);
                            claude_state.set_text(
                                "Finish signing in with your Claude account in the browser (Open the sign-in page if it did not open). \
                                 If the page shows a code, paste it here and press Send code.",
                            );
                        }
                        Err(finished) => {
                            claude_input.borrow_mut().take();
                            button.set_sensitive(true);
                            claude_link.set_visible(false);
                            claude_code.set_visible(false);
                            claude_send.set_visible(false);
                            if finished {
                                check_claude();
                                refresh.emit_clicked();
                            } else {
                                claude_state.set_text("The Claude sign-in did not finish. Try again.");
                            }
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }

    sign_ins
}

/// Codex runs with AssCode's own Codex home (so its global AGENTS.md stays out); it needs its own sign-in once.
pub(super) fn codex(desk: &Desk, settings_view: &gtk::Box, hosted_login: bool) {
    let refresh = &desk.refresh;
    settings_view.append(&label("Codex sign-in for AssCode", "detail-title"));
    let codex_state = label("Checking…", "muted");
    codex_state.set_widget_name("codex-login-state");
    codex_state.set_wrap(true);
    codex_state.set_selectable(true);
    settings_view.append(&codex_state);
    let codex_login = gtk::Button::with_label("Log in to Codex");
    codex_login.set_widget_name("codex-login");
    codex_login.set_halign(gtk::Align::Start);
    settings_view.append(&codex_login);
    let check_codex: Rc<dyn Fn()> = {
        let codex_state = codex_state.clone();
        Rc::new(move || {
            let (send, receive) = mpsc::channel();
            thread::spawn(move || {
                let _ = send.send(asscode_providers::codex_login_status());
            });
            let codex_state = codex_state.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || match receive.try_recv() {
                Ok(result) => {
                    codex_state.set_text(&match result {
                        Ok(text) => text,
                        Err(error) => format!(
                            "{error:#}. AssCode gives Codex its own home folder so your global ~/.codex/AGENTS.md is not mixed in; \
                             sign in once here (your normal Codex login is not touched)."
                        ),
                    });
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            });
        })
    };
    if hosted_login {
        check_codex();
    } else {
        codex_login.set_sensitive(false);
        codex_state.set_text("Codex login disabled by provider settings.");
    }
    {
        let codex_state = codex_state.clone();
        let check_codex = Rc::clone(&check_codex);
        let refresh = refresh.clone();
        codex_login.connect_clicked(move |button| {
            let mut child = match asscode_providers::codex_login() {
                Ok(child) => child,
                Err(error) => {
                    codex_state.set_text(&format!("{error:#}"));
                    return;
                }
            };
            button.set_sensitive(false);
            codex_state.set_text("Starting Codex sign-in… finish it in your browser.");
            let (send, receive) = mpsc::channel::<std::result::Result<String, bool>>();
            for stream in [child.stdout.take().map(|out| Box::new(out) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|err| Box::new(err) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                let send = send.clone();
                thread::spawn(move || {
                    use std::io::BufRead;
                    for line in std::io::BufReader::new(stream).lines().map_while(|line| line.ok()) {
                        if let Some(start) = line.find("https://") {
                            let link: String = line[start..].split_whitespace().next().unwrap_or_default().to_owned();
                            let _ = send.send(Ok(link));
                        }
                    }
                });
            }
            thread::spawn(move || {
                let finished = child.wait().is_ok_and(|status| status.success());
                let _ = send.send(Err(finished));
            });
            let codex_state = codex_state.clone();
            let check_codex = Rc::clone(&check_codex);
            let refresh = refresh.clone();
            let button = button.clone();
            glib::timeout_add_local(Duration::from_millis(200), move || {
                for message in receive.try_iter() {
                    match message {
                        Ok(link) => codex_state.set_text(&format!(
                            "Finish signing in with your ChatGPT account in the browser. If it did not open, open this link: {link}"
                        )),
                        Err(finished) => {
                            button.set_sensitive(true);
                            if finished {
                                // Its safety check runs by itself with the first message or job that uses it.
                                check_codex();
                                refresh.emit_clicked();
                            } else {
                                codex_state.set_text("The Codex sign-in did not finish. Try again.");
                            }
                            return glib::ControlFlow::Break;
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        });
    }
}
