//! The Chat page: tabs, a model's question, tool calls and an answer as it is written.
use super::{operator::Story, *};

/// Chat: an earlier chat opens from the list into a tab and shows its conversation; a new chat needs a provider.
pub(super) fn first_chats(story: &Story) -> (asscode_core::chat::Chat, gtk::TextView) {
    let Story { store, window, root, notice, .. } = story;
    let earlier =
        asscode_core::chat::create(store, asscode_providers::Provider::Claude, Some("haiku".into()), None).unwrap();
    asscode_core::chat::send(store, &earlier.id, "Earlier question about wombats").unwrap();
    asscode_core::chat::note(store, &earlier.id, "Stopped by you.").unwrap();
    widget::<gtk::ToggleButton>(root, "nav-8").set_active(true);
    let open_chat = widget::<gtk::DropDown>(root, "open-chat");
    wait_for(|| open_chat.model().is_some_and(|model| model.n_items() == 2));
    open_chat.set_selected(1);
    let chat_view = widget::<gtk::TextView>(root, "chat-view");
    let shown = || {
        let buffer = chat_view.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    wait_for(|| shown().contains("Earlier question about wombats") && shown().contains("Stopped by you."));
    assert!(widget::<gtk::Label>(root, "chat-about").text().contains("Claude · haiku · no tools"));
    wait_for(|| widget::<gtk::Button>(root, "chat-evidence").is_visible());
    assert_eq!(asscode_core::chat::open_tabs(store), vec![earlier.id.clone()]);
    widget::<gtk::Button>(root, "new-chat").emit_clicked();
    assert!(
        widget::<gtk::CheckButton>(root, "chat-tools").is_active(),
        "a new chat has tools on when a policy is open"
    );
    let input = widget::<gtk::TextView>(root, "chat-input");
    input.buffer().set_text("hello");
    widget::<gtk::Button>(root, "chat-send").emit_clicked();
    wait_for(|| notice.text().contains("Choose who to talk to"));
    wait_for(|| {
        shown().is_empty() && widget::<gtk::Label>(root, "page-summary").text().contains("Each tab is one conversation")
    });
    let chat_provider = widget::<gtk::DropDown>(root, "chat-provider");
    // Named models: Claude offers Fable and Opus by name.
    let claude_index = (1..chat_provider.model().unwrap().n_items()).find(|index| {
        chat_provider.model().unwrap().item(*index).and_downcast::<gtk::StringObject>().unwrap().string() == "Claude"
    });
    if let Some(index) = claude_index {
        chat_provider.set_selected(index);
        let models = widget::<gtk::DropDown>(root, "chat-model").model().unwrap();
        let names: Vec<String> = (0..models.n_items())
            .map(|index| models.item(index).and_downcast::<gtk::StringObject>().unwrap().string().to_string())
            .collect();
        assert!(
            names.iter().any(|name| name.starts_with("Fable")) && names.iter().any(|name| name.starts_with("Opus")),
            "{names:?}"
        );
        // Claude brings the crab.
        let crab = widget::<gtk::DrawingArea>(root, "chat-crab");
        wait_for(|| crab.is_mapped());
        chat_provider.set_selected(0);
        wait_for(|| !crab.is_visible());
    }
    // Codex is offered before it is set up. Sending to it asks for the sign-in, sends nothing, keeps the text and leads
    // to Settings.
    let away = (1..chat_provider.model().unwrap().n_items()).find(|index| {
        let name = chat_provider.model().unwrap().item(*index).and_downcast::<gtk::StringObject>().unwrap().string();
        name.ends_with("(not signed in yet)")
    });
    if let Some(index) = away {
        let chats = asscode_core::chat::list(store).len();
        chat_provider.set_selected(index);
        input.buffer().set_text("Keep this text.");
        widget::<gtk::Button>(root, "chat-send").emit_clicked();
        let dialog = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .find(|window| window.widget_name() == "sign-in-dialog" && window.is_visible())
        };
        wait_for(|| dialog().is_some());
        if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_SIGN_IN") {
            let dialog = dialog().unwrap().downcast::<gtk::Window>().unwrap();
            let paintable = gtk::WidgetPaintable::new(dialog.child().as_ref());
            wait_for(|| paintable.intrinsic_width() > 0);
            let (width, height) = (paintable.intrinsic_width(), paintable.intrinsic_height());
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
            let node = snapshot.to_node().unwrap();
            dialog.native().unwrap().renderer().unwrap().render_texture(node, None).save_to_png(path).unwrap();
        }
        let text = || {
            let buffer = input.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
        };
        assert_eq!(text(), "Keep this text.");
        assert_eq!(asscode_core::chat::list(store).len(), chats, "nothing was sent");
        widget::<gtk::Button>(&dialog().unwrap(), "sign-in-open").emit_clicked();
        wait_for(|| dialog().is_none() && widget::<gtk::Label>(root, "claude-login-state").is_mapped());
        assert_eq!(text(), "Keep this text.");
        widget::<gtk::ToggleButton>(root, "nav-8").set_active(true);
        wait_for(|| input.is_mapped());
        input.buffer().set_text("");
        chat_provider.set_selected(0);
    }
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_CHAT") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
    if std::env::var_os("ASSCODE_DESKTOP_LIVE_CHAT").is_some() {
        live_chat(story, &input, &chat_provider, &earlier);
    }
    (earlier, input)
}

/// A real message through the window, only when asked (it uses the Claude plan).
fn live_chat(story: &Story, input: &gtk::TextView, chat_provider: &gtk::DropDown, earlier: &asscode_core::chat::Chat) {
    let Story { store, window, root, .. } = story;
    let shown = || edit_text(&widget::<gtk::TextView>(root, "chat-view"));
    // The desktop binary `cargo build` made, found from this test binary's location.
    let exe = std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join("debug/asscode-desktop"))
        .chain(std::env::current_exe().unwrap().ancestors().map(|dir| dir.join("asscode-desktop")))
        .find(|path| path.is_file() && path != &std::env::current_exe().unwrap())
        .expect("run `cargo build` first so the desktop binary exists");
    unsafe { std::env::set_var("ASSCODE_CHAT_WORKER", &exe) };
    let claude = (1..chat_provider.model().unwrap().n_items())
        .find(|index| {
            chat_provider.model().unwrap().item(*index).and_downcast::<gtk::StringObject>().unwrap().string()
                == "Claude"
        })
        .expect("Claude available");
    chat_provider.set_selected(claude);
    let chat_model = widget::<gtk::DropDown>(root, "chat-model");
    let haiku = (0..chat_model.model().unwrap().n_items())
        .find(|index| {
            chat_model
                .model()
                .unwrap()
                .item(*index)
                .and_downcast::<gtk::StringObject>()
                .unwrap()
                .string()
                .starts_with("Haiku")
        })
        .expect("haiku model");
    chat_model.set_selected(haiku);
    input.buffer().set_text("Remember the code word KESTREL-93. Reply only OK.");
    widget::<gtk::Button>(root, "chat-send").emit_clicked();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let answered = |count: usize| {
        let chats = asscode_core::chat::list(store);
        chats
            .iter()
            .find(|chat| chat.id != earlier.id)
            .is_some_and(|chat| asscode_core::chat::messages(store, &chat.id).len() >= count)
            && widget::<gtk::Button>(root, "chat-send").is_sensitive()
    };
    while !answered(2) && std::time::Instant::now() < deadline {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    input.buffer().set_text("What was the code word? Reply with it only.");
    widget::<gtk::Button>(root, "chat-send").emit_clicked();
    while !answered(4) && std::time::Instant::now() < deadline {
        gtk::glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    wait_for(|| shown().contains("KESTREL-93\n"));
    let tabs = asscode_core::chat::open_tabs(store);
    assert_eq!(tabs.len(), 2, "the new chat became a tab next to the earlier one");
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_CHAT_LIVE") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &child, &path).is_ok());
    }
}

/// A model's question: the window shows it; picking an option and Answer hands that answer back.
pub(super) fn question(story: &Story, earlier: &asscode_core::chat::Chat) {
    let Story { store, .. } = story;
    let earlier_dir = store.join("chats").join(&earlier.id).join("turns/1");
    let options = vec![
        asscode_store::questions::Choice {
            label: "Slots (Recommended)".into(),
            description: "Three manual save slots".into(),
        },
        asscode_store::questions::Choice { label: "Autosave".into(), description: "Every five minutes".into() },
    ];
    let id = asscode_store::questions::ask(store, "How should saving work?", options, false, &earlier_dir).unwrap();
    let question_window = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .find(|candidate| candidate.widget_name() == "question-window" && candidate.is_visible())
    };
    wait_for(|| question_window().is_some());
    let asked = question_window().unwrap().upcast::<gtk::Widget>();
    let mut options = Vec::new();
    let mut next = Some(asked.clone());
    while let Some(node) = next {
        if node.widget_name() == "question-option" {
            options.push(node.clone().downcast::<gtk::CheckButton>().unwrap());
        }
        next = node.first_child().or_else(|| {
            let mut climb = Some(node.clone());
            while let Some(up) = climb {
                if up == asked {
                    return None;
                }
                if let Some(sibling) = up.next_sibling() {
                    return Some(sibling);
                }
                climb = up.parent();
            }
            None
        });
    }
    assert_eq!(options.len(), 2);
    options[1].set_active(true);
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_QUESTION2") {
        let dialog = question_window().unwrap();
        let content = dialog.child().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| content.width() > 0 && capture_view(&dialog, &content, &path).is_ok());
    }
    widget::<gtk::Button>(&asked, "question-answer").emit_clicked();
    wait_for(|| question_window().is_none());
    let answer = asscode_store::questions::take_answer(store, &id).unwrap();
    assert_eq!(answer.chosen, vec!["Autosave".to_string()]);
}

/// A click on a notification: the supervisor leaves a request in the store; the window goes there by itself.
pub(super) fn notification(story: &Story, earlier: &asscode_core::chat::Chat) {
    let Story { store, root, .. } = story;
    widget::<gtk::ToggleButton>(root, "nav-7").set_active(true);
    fs::write(store.join("open-request.json"), r#"{"page":2}"#).unwrap();
    wait_for(|| widget::<gtk::ToggleButton>(root, "nav-2").is_active() && !store.join("open-request.json").exists());
    fs::write(
        store.join("open-request.json"),
        serde_json::to_vec(&json!({"page": crate::backend::PAGE_CHAT, "chat": earlier.id})).unwrap(),
    )
    .unwrap();
    wait_for(|| {
        let buffer = widget::<gtk::TextView>(root, "chat-view").buffer();
        widget::<gtk::ToggleButton>(root, "nav-8").is_active()
            && buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).contains("Earlier question about wombats")
    });
}

/// Tool calls: none in the conversation, all in the one tree at the top, which starts closed.
pub(super) fn tool_tree(story: &Story) {
    let Story { store, root, .. } = story;
    let tooled =
        asscode_core::chat::create(store, asscode_providers::Provider::Claude, Some("haiku".into()), None).unwrap();
    let turn = asscode_core::chat::send(store, &tooled.id, "Check the build").unwrap();
    let turn_dir = store.join("chats").join(&tooled.id).join("turns").join(turn.to_string());
    fs::write(turn_dir.join("stream.txt"), "Let me look at the build first.\n[tool: bash {\"command\":\"cargo build 2>&1 | tail -3\"}]\nIt builds. Now the notes:\n[tool: read_file {\"path\":\".env\"}]\nThe build is fine; the .env file is hidden from me.").unwrap();
    fs::write(turn_dir.join("tools.jsonl"), "{\"tool\":\"bash\",\"args\":{\"command\":\"cargo build 2>&1 | tail -3\"},\"verdict\":\"ok\",\"detail\":\"exit status 0\"}\n{\"tool\":\"read_file\",\"args\":{\"path\":\".env\"},\"verdict\":\"refused\",\"detail\":\"no such file or folder in the workspace\"}\n").unwrap();
    let messages = store.join("chats").join(&tooled.id).join("messages.jsonl");
    let mut log = fs::read_to_string(&messages).unwrap();
    log.push_str(
        &serde_json::to_string(&asscode_core::chat::Message {
            role: "model".into(),
            text: "The build is fine; the .env file is hidden from me.".into(),
            time: 1797070002,
            turn: Some(turn),
        })
        .unwrap(),
    );
    log.push('\n');
    fs::write(&messages, log).unwrap();
    fs::write(
        store.join("open-request.json"),
        serde_json::to_vec(&json!({"page": crate::backend::PAGE_CHAT, "chat": tooled.id})).unwrap(),
    )
    .unwrap();
    let tree = widget::<gtk::Expander>(root, "chat-tools-tree");
    let expanders = || named(tree.upcast_ref(), "chat-tool");
    wait_for(|| tree.is_visible() && tree.label().unwrap() == "2 tool calls, 1 failed");
    assert!(!tree.is_expanded(), "the tree starts closed");
    assert!(expanders().is_empty(), "calls are drawn when they are looked at");
    let talk = widget::<gtk::TextView>(root, "chat-view");
    assert!(named(talk.upcast_ref(), "").is_empty(), "no tool call in the conversation");
    // Above the conversation on the page.
    let below = tree.compute_point(&talk, &gtk::graphene::Point::zero()).unwrap();
    assert!(below.y() < 0., "{below:?}");
    tree.set_expanded(true);
    wait_for(|| expanders().len() == 2);
    assert_eq!(
        named(tree.upcast_ref(), "chat-tool-group")[0].label().unwrap(),
        "2 tool calls, 1 failed · Check the build"
    );
    let shown_text = {
        let buffer = widget::<gtk::TextView>(root, "chat-view").buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    let titles: Vec<String> = expanders().iter().map(|expander| expander.label().unwrap().to_string()).collect();
    assert_eq!(titles, vec!["bash  cargo build 2>&1 | tail -3  ✓".to_string(), "read_file  .env  ✗".to_string()]);
    assert!(expanders().iter().all(|expander| !expander.is_expanded()), "tool calls start collapsed");
    assert!(shown_text.contains("Let me look at the build first.") && shown_text.contains("It builds. Now the notes:"));
    assert_eq!(shown_text.matches("The build is fine").count(), 1, "the answer is shown once: {shown_text}");
    let first_pos = shown_text.find("Let me look").unwrap();
    let second_pos = shown_text.find("It builds").unwrap();
    assert!(first_pos < second_pos);
    assert!(shown_text.contains("first.\n\nIt builds"), "comments stay apart: {shown_text:?}");
    // Opened stays open when a new message arrives.
    expanders()[0].set_expanded(true);
    asscode_core::chat::note(store, &tooled.id, "A later note.").unwrap();
    wait_for(|| {
        let buffer = widget::<gtk::TextView>(root, "chat-view").buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).contains("A later note.")
    });
    wait_for(|| expanders().len() == 2 && expanders()[0].is_expanded() && !expanders()[1].is_expanded());
}

/// While an answer streams, only new output is added: the tool call row stays the same widget (no redraw), its
/// mark changes in place, and the end of the turn redraws nothing either.
pub(super) fn live_answer(story: &Story, input: &gtk::TextView) {
    let Story { sandbox, store, window, root, .. } = story;
    let tree = widget::<gtk::Expander>(root, "chat-tools-tree");
    let expanders = || named(tree.upcast_ref(), "chat-tool");
    let live_chat =
        asscode_core::chat::create(store, asscode_providers::Provider::Claude, Some("haiku".into()), None).unwrap();
    let live_turn = asscode_core::chat::send(store, &live_chat.id, "Build it").unwrap();
    let live_dir = store.join("chats").join(&live_chat.id).join("turns").join(live_turn.to_string());
    fs::write(store.join("chats").join(&live_chat.id).join("running"), std::process::id().to_string()).unwrap();
    fs::write(live_dir.join("stream.txt"), "Working on it.\n[tool: bash {\"command\":\"make\"}]\n").unwrap();
    fs::write(
        store.join("open-request.json"),
        serde_json::to_vec(&json!({"page": crate::backend::PAGE_CHAT, "chat": live_chat.id})).unwrap(),
    )
    .unwrap();
    let view_text = || {
        let buffer = widget::<gtk::TextView>(root, "chat-view").buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    };
    wait_for(|| expanders().len() == 1 && view_text().contains("Working on it."));
    let send_correction = widget::<gtk::Button>(root, "chat-send");
    assert!(send_correction.tooltip_text().is_some_and(|t| t.starts_with("Queue")), "busy send reads Queue");
    input.buffer().set_text("Also check the empty case");
    send_correction.emit_clicked();
    wait_for(|| asscode_core::chat::queued_count(store, &live_chat.id).unwrap() == 1);
    assert_eq!(input.buffer().char_count(), 0);
    assert_eq!(asscode_core::chat::turns(store, &live_chat.id).len(), 1);
    // Queued, never put into the running answer's tool results.
    assert!(asscode_mcp::updates::pending(&live_dir).is_empty(), "a queued message reached the running answer");
    input.buffer().set_text(&"q".repeat(2200));
    send_correction.emit_clicked();
    assert_eq!(input.buffer().char_count(), 0);
    assert_eq!(asscode_core::chat::queued_count(store, &live_chat.id).unwrap(), 2);
    input.buffer().set_text("check my attachments");
    drop_draft_files(root, sandbox.path());
    let keys = input
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|o| o.downcast::<gtk::EventControllerKey>().ok())
        .find(|c| c.name().as_deref() == Some("chat-send-keys"))
        .unwrap();
    assert!(
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&gtk::gdk::Key::Return, &0u32, &gtk::gdk::ModifierType::CONTROL_MASK]
        )
    );
    assert_eq!(input.buffer().char_count(), 0);
    assert_eq!(asscode_core::chat::queued_count(store, &live_chat.id).unwrap(), 3);
    assert_eq!(draft_row(root).observe_children().n_items(), 0);
    let row = expanders()[0].clone();
    assert_eq!(row.label().unwrap().as_str(), "bash  make  …");
    fs::write(
        live_dir.join("tools.jsonl"),
        "{\"tool\":\"bash\",\"args\":{\"command\":\"make\"},\"verdict\":\"ok\",\"detail\":\"exit status 0\"}\n",
    )
    .unwrap();
    fs::write(live_dir.join("stream.txt"), "Working on it.\n[tool: bash {\"command\":\"make\"}]\nIt builds. Done.")
        .unwrap();
    wait_for(|| view_text().contains("It builds. Done.") && row.label().unwrap().as_str() == "bash  make  ✓");
    assert!(expanders().len() == 1 && expanders()[0] == row, "the row was updated in place, not redrawn");
    assert_eq!(tree.label().unwrap(), "1 tool call · latest: bash  make  ✓", "the closed line says what runs now");
    message_box(story, input);
    // A title given during the answer shows in the tab without a click.
    let tabs = || {
        let mut names = Vec::new();
        let mut next = widget::<gtk::Box>(root, "chat-tabs").first_child();
        while let Some(pair) = next {
            let button = pair.first_child().and_downcast::<gtk::ToggleButton>().unwrap();
            names.push(button.tooltip_text().unwrap().to_string());
            next = pair.next_sibling();
        }
        names
    };
    assert!(tabs().contains(&"Build it".to_string()), "{:?}", tabs());
    let mut renamed = asscode_core::chat::load(store, &live_chat.id).unwrap();
    renamed.title = "Build and test report".into();
    asscode_core::chat::save(store, &renamed).unwrap();
    wait_for(|| tabs().contains(&"Build and test report".to_string()));
    let follow = widget::<gtk::CheckButton>(root, "chat-follow");
    assert!(follow.is_active());
    let scroll = widget::<gtk::TextView>(root, "chat-view").vadjustment().unwrap();
    let bottom = || {
        scroll.upper() > scroll.page_size() * 2. && (scroll.upper() - scroll.page_size() - scroll.value()).abs() < 2.
    };
    let stream = format!(
        "Working on it.\n[tool: bash {{\"command\":\"make\"}}]\n{}\n## Build report\n**Results** and `cargo` checks\n\n- The workspace compiled.\n- The GTK fixture opened.\n- No live model was called.\n\n### Reproduce locally\n\n```sh\necho '<sample>'\ncargo fmt --all --check\ncargo test --locked --workspace\n```\nIt builds. Done.",
        (1..=130).map(|n| format!("Checking module {n} of 130…\n")).collect::<String>()
    );
    fs::write(live_dir.join("stream.txt"), &stream).unwrap();
    wait_for(|| view_text().contains("Results and cargo"));
    wait_for(bottom);
    // Fenced code is a code box (a widget in the chat view), not buffer text; its fence lines are never shown.
    assert!(!view_text().contains("```sh"), "fence line shown as text");
    assert!(has_label_starting(root, "echo '<sample>'"), "code block not drawn as a code box");
    let copy = widget::<gtk::Button>(root, "chat-copy-code");
    assert_eq!(copy.cursor().unwrap().name().as_deref(), Some("pointer"));
    if let Some(coord) = std::env::var_os("ASSCODE_COPY_PROOF") {
        let bounds = copy.compute_bounds(root).unwrap();
        fs::write(coord, format!("{} {}", bounds.x() + bounds.width() / 2., bounds.y() + bounds.height() / 2.))
            .unwrap();
        let start = Instant::now();
        wait_for(|| start.elapsed() > Duration::from_secs(3));
    }
    follow.set_active(false);
    scroll.set_value(150.);
    fs::write(live_dir.join("stream.txt"), format!("{stream}\nExtra result")).unwrap();
    wait_for(|| view_text().contains("Extra result"));
    for _ in 0..12 {
        glib::MainContext::default().iteration(false);
        thread::sleep(Duration::from_millis(15));
    }
    wait_for(|| (scroll.value() - 150.).abs() < 2.);
    fs::remove_file(store.join("chats").join(&live_chat.id).join("running")).unwrap();
    let messages = store.join("chats").join(&live_chat.id).join("messages.jsonl");
    let mut log = fs::read_to_string(&messages).unwrap();
    log.push_str(
        &serde_json::to_string(&asscode_core::chat::Message {
            role: "model".into(),
            text: "It builds. Done.".into(),
            time: 1797070003,
            turn: Some(live_turn),
        })
        .unwrap(),
    );
    log.push('\n');
    fs::write(&messages, log).unwrap();
    wait_for(|| send_correction.tooltip_text().is_some_and(|t| t.starts_with("Send")));
    for _ in 0..4 {
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        thread::sleep(Duration::from_millis(120));
    }
    wait_for(bottom);
    follow.set_active(true);
    assert!(expanders().len() == 1 && expanders()[0] == row, "the end of the turn redrew nothing");
    assert_eq!(view_text().matches("It builds. Done.").count(), 1, "{}", view_text());
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_TOOLS") {
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        let path = PathBuf::from(path);
        wait_for(|| capture_view(&app_window, &app_window, &path).is_ok());
    }
}

/// The message box grows with its text to half the page and then scrolls; a drag sets it.
fn message_box(story: &Story, input: &gtk::TextView) {
    let Story { window, root, .. } = story;
    let box_height = || input.parent().and_then(|scroll| scroll.parent()).unwrap().height();
    let page = widget::<gtk::Expander>(root, "chat-tools-tree").parent().unwrap();
    wait_for(|| box_height() == crate::chat_ui::composer::REST);
    input.buffer().set_text(&"line\n".repeat(12));
    wait_for(|| box_height() > 180);
    input.buffer().set_text(&"line\n".repeat(400));
    wait_for(|| box_height() == page.height() / 2);
    let end = widget::<gtk::TextView>(root, "chat-view").vadjustment().unwrap();
    wait_for(|| end.value() + end.page_size() >= end.upper() - 2.);
    if let Some(path) = std::env::var_os("ASSCODE_DESKTOP_PROOF_HALF") {
        let child = window.child().unwrap().downcast::<gtk::Box>().unwrap();
        let app_window = window.clone().downcast::<gtk::ApplicationWindow>().unwrap();
        wait_for(|| capture_view(&app_window, &child, &PathBuf::from(&path)).is_ok());
    }
    input.buffer().set_text("");
    wait_for(|| box_height() == crate::chat_ui::composer::REST);
}

/// Every tool row (or any expander, when `name` is empty) under `from`, by its label.
fn named(from: &gtk::Widget, name: &str) -> Vec<gtk::Expander> {
    let mut found = Vec::new();
    let mut pending = vec![from.clone()];
    while let Some(current) = pending.pop() {
        if let Ok(expander) = current.clone().downcast::<gtk::Expander>()
            && (name.is_empty() || expander.widget_name() == name)
        {
            found.push(expander);
        }
        let mut child = current.first_child();
        while let Some(next) = child {
            pending.push(next.clone());
            child = next.next_sibling();
        }
    }
    found.sort_by_key(|expander| expander.label().map(|label| label.to_string()).unwrap_or_default());
    found
}
