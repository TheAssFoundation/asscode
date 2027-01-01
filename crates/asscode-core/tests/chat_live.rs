//! Real chats through the installed CLIs (plan usage: a few tiny requests). Run with `--ignored`.
//! The tools come from the `asscode` found on PATH: put `target/debug` first to test this build, with a private
//! XDG_DATA_HOME, or its safety check replaces the installed program's record.
use asscode_core::chat;
use asscode_providers::Provider;
use std::fs;

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    dir
}

fn last(store: &std::path::Path, id: &str) -> chat::Message {
    chat::messages(store, id).pop().unwrap()
}

fn remembers(provider: Provider, model: Option<&str>) {
    let dir = store();
    let store = dir.path();
    let made = chat::create(store, provider, model.map(String::from), None).unwrap();
    let turn = chat::send(store, &made.id, "Remember the code word OSPREY-58. Reply only OK.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let turn = chat::send(store, &made.id, "What was the code word? Reply with it only.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let answer = last(store, &made.id);
    assert_eq!(answer.role, "model");
    assert!(answer.text.contains("OSPREY-58"), "the chat forgot: {answer:?}");
    let saved = chat::load(store, &made.id).unwrap();
    assert!(saved.session.started && saved.session.id.is_some());
    // The chat's own provider names it with the first answer (since 25 December 2026).
    assert!(!saved.title.is_empty() && saved.title.chars().count() <= 61, "{}", saved.title);
    assert_eq!(chat::messages(store, &made.id).len(), 4);
}

#[test]
#[ignore = "uses the Claude plan"]
fn claude_chat_remembers() {
    remembers(Provider::Claude, Some("haiku"));
}

#[test]
#[ignore = "uses the ChatGPT plan"]
fn codex_chat_remembers() {
    remembers(Provider::OpenAi, None);
}

#[test]
#[ignore = "uses the Claude plan"]
fn claude_chat_uses_tools_and_undo() {
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("notes.txt"), "alpha\n").unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), Some(policy)).unwrap();
    let turn = chat::send(
        store,
        &made.id,
        "Use edit_file to change alpha to beta in notes.txt, then tell me the file's contents.",
    )
    .unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    assert_eq!(fs::read_to_string(workspace.join("notes.txt")).unwrap(), "beta\n");
    let turn =
        chat::send(store, &made.id, "Now use bash to append the line gamma to notes.txt (echo gamma >> notes.txt).")
            .unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    assert_eq!(fs::read_to_string(workspace.join("notes.txt")).unwrap(), "beta\ngamma\n");
    assert_eq!(chat::undoable(store, &made.id), 2);
    assert!(chat::diffs(store, &made.id).contains("+beta"));
    chat::undo(store, &made.id).unwrap();
    assert_eq!(fs::read_to_string(workspace.join("notes.txt")).unwrap(), "alpha\n");
    assert_eq!(chat::undoable(store, &made.id), 0);
}

#[test]
fn a_finished_job_continues_as_a_chat() {
    let dir = store();
    let store = dir.path();
    let prompt = store.join("prompt.txt");
    fs::write(&prompt, "Plan the save system.").unwrap();
    let spec: asscode_core::queue::TaskSpec = serde_json::from_value(serde_json::json!({
        "key": "job-1", "title": "Save system plan", "priority": "normal", "handoff_key": null,
        "steps": [{"kind": "provider", "provider": "claude", "model": "haiku", "prompt": prompt, "timeout_secs": 60, "policy": null}]
    }))
    .unwrap();
    asscode_core::queue::Queue::open(store, true).unwrap().add(spec).unwrap();
    let attempt = store.join("attempts/1");
    fs::create_dir_all(&attempt).unwrap();
    fs::write(attempt.join("task"), "job-1").unwrap();
    fs::write(attempt.join("result.json"), r#"{"answer": "Use slots with checksums."}"#).unwrap();
    let made = chat::from_task(store, "job-1").unwrap();
    assert_eq!((made.provider, made.model.as_deref()), (Provider::Claude, Some("haiku")));
    assert_eq!(made.title, "Continued: Save system plan");
    let shown = chat::messages(store, &made.id);
    assert_eq!(shown.iter().map(|message| message.role.as_str()).collect::<Vec<_>>(), ["you", "model"]);
    assert_eq!(shown[1].text, "Use slots with checksums.");
    // The first message carries the job, later ones do not.
    let turn = chat::send(store, &made.id, "Now add cloud saves.").unwrap();
    let first =
        fs::read_to_string(store.join("chats").join(&made.id).join("turns").join(turn.to_string()).join("prompt.txt"))
            .unwrap();
    assert!(
        first.contains("Plan the save system.")
            && first.contains("Use slots with checksums.")
            && first.ends_with("Now add cloud saves.")
    );
    assert!(chat::from_task(store, "missing").is_err());
}

#[test]
#[ignore = "uses the Claude plan; run on its own (it sets XDG_CONFIG_HOME)"]
fn instructions_and_memory_reach_every_chat() {
    let dir = store();
    let store = dir.path();
    let config = store.join("config");
    fs::create_dir_all(config.join("asscode")).unwrap();
    fs::write(config.join("asscode/AGENTS.md"), "Always end every reply with the word MANGO.\n").unwrap();
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &config) };
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("AGENTS.md"), "Always start every reply with the word BANANA.\n").unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let first = chat::create(store, Provider::Claude, Some("haiku".into()), Some(policy.clone())).unwrap();
    let turn = chat::send(store, &first.id, "Say hello in three words.").unwrap();
    assert_eq!(chat::turn_worker(store, &first.id, turn), 0, "{:?}", last(store, &first.id));
    let reply = last(store, &first.id).text;
    assert!(
        reply.trim_start().trim_start_matches(['*', '#', ' ']).starts_with("BANANA"),
        "project AGENTS.md was not followed: {reply}"
    );
    assert!(
        reply.trim_end().trim_end_matches(['.', '!', '*']).ends_with("MANGO"),
        "global instructions were not followed: {reply}"
    );
    let turn = chat::send(
        store,
        &first.id,
        "Use the remember tool to save this note exactly: The deploy target is staging-7.",
    )
    .unwrap();
    assert_eq!(chat::turn_worker(store, &first.id, turn), 0, "{:?}", last(store, &first.id));
    let notes = asscode_store::memory::load(store, &workspace.canonicalize().unwrap()).notes;
    assert!(notes.iter().any(|note| note.text.contains("staging-7")), "no memory note saved: {notes:?}");
    // A brand-new chat in the same workspace knows it.
    let second = chat::create(store, Provider::Claude, Some("haiku".into()), Some(policy)).unwrap();
    let turn = chat::send(
        store,
        &second.id,
        "According to your memory notes for this workspace, what is the deploy target? Do not use any tools.",
    )
    .unwrap();
    assert_eq!(chat::turn_worker(store, &second.id, turn), 0, "{:?}", last(store, &second.id));
    let reply = last(store, &second.id).text;
    assert!(reply.contains("staging-7"), "the new chat did not get the memory note: {reply}");
}

#[test]
#[ignore = "uses the Claude plan and takes about two minutes"]
fn a_chat_waits_for_the_owners_decision() {
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), Some(policy)).unwrap();
    // The owner takes 90 seconds to answer.
    let owner = {
        let store = store.to_path_buf();
        std::thread::spawn(move || {
            for _ in 0..1200 {
                if let Some(question) = asscode_store::questions::pending(&store).into_iter().next() {
                    std::thread::sleep(std::time::Duration::from_secs(90));
                    asscode_store::questions::answer(
                        &store,
                        &question.id,
                        &asscode_store::questions::Answer {
                            chosen: vec![question.options[1].label.clone()],
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    return Some(question);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            None
        })
    };
    let turn = chat::send(store, &made.id, "I have not decided the colour of the start button yet. Ask me with ask_owner, \
        offering exactly two options: Green (Recommended) and Purple. Then tell me in one sentence which colour I picked.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let question = owner.join().unwrap().expect("the model asked");
    assert_eq!(question.options.len(), 2);
    let reply = last(store, &made.id).text;
    assert!(
        reply.contains(&question.options[1].label.replace(" (Recommended)", "")),
        "the answer did not reach the model: {reply}"
    );
}

/// Nothing in the message says how to ask: the instructions alone make the model collect its decisions.
#[test]
#[ignore = "uses the Claude plan"]
fn a_chat_asks_its_decisions_together() {
    use asscode_store::questions::{self, Answer};
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let model = std::env::var("ASSCODE_TEST_MODEL").unwrap_or_else(|_| "haiku".into());
    let made = chat::create(store, Provider::Claude, Some(model), Some(policy)).unwrap();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The owner takes the last option of every question, window by window.
    let owner = {
        let (store, done) = (store.to_path_buf(), std::sync::Arc::clone(&done));
        std::thread::spawn(move || {
            let mut windows = Vec::new();
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let shown = questions::next_window(&store);
                if !shown.is_empty() {
                    let answers: Vec<_> = shown
                        .iter()
                        .map(|each| {
                            let chosen = vec![each.options.last().unwrap().label.clone()];
                            (each.id.clone(), Answer { chosen, ..Default::default() })
                        })
                        .collect();
                    questions::answer_all(&store, &answers).unwrap();
                    windows.push(shown);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            windows
        })
    };
    let turn = chat::send(store, &made.id, "Ask me three made-up decisions about a pizza, then tell me what I picked.")
        .unwrap();
    let ended = chat::turn_worker(store, &made.id, turn);
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let windows = owner.join().unwrap();
    let reply = last(store, &made.id).text;
    for window in &windows {
        println!("WINDOW with {} question(s)", window.len());
        for each in window {
            println!("  {} {:?}", each.question, each.options.iter().map(|o| &o.label).collect::<Vec<_>>());
        }
    }
    println!("REPLY: {reply}");
    assert_eq!(ended, 0, "{reply}");
    assert_eq!(windows.iter().map(Vec::len).collect::<Vec<_>>(), [3], "one window with all three");
    for each in &windows[0] {
        let picked = each.options.last().unwrap().label.to_lowercase();
        assert!(reply.to_lowercase().contains(picked.trim()), "{picked} is missing from the reply");
    }
}

/// The answer is only in a note too old to be given to the chat, and the message does not say where to look.
#[test]
#[ignore = "uses the Claude plan"]
fn a_chat_finds_an_archived_note() {
    use asscode_store::memory;
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let real = workspace.canonicalize().unwrap();
    memory::add(
        store,
        &real,
        "The lighthouse level crashed because of a texture named kelp_07; it was removed.",
        "model",
    )
    .unwrap();
    for index in 0..60 {
        memory::add(store, &real, &format!("Render {index} was fine. {}", "ok ".repeat(300)), "model").unwrap();
    }
    assert!(!memory::as_instructions(store, &real).contains("kelp_07"));
    let model = std::env::var("ASSCODE_TEST_MODEL").unwrap_or_else(|_| "haiku".into());
    let made = chat::create(store, Provider::Claude, Some(model), Some(policy)).unwrap();
    let turn = chat::send(store, &made.id, "Why did the lighthouse level crash back then? One sentence.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let reply = last(store, &made.id).text;
    let log = store.join("chats").join(&made.id).join(format!("turns/{turn}/tools.jsonl"));
    println!("TOOLS:\n{}\nREPLY: {reply}", fs::read_to_string(log).unwrap_or_default());
    assert!(reply.contains("kelp_07"), "the archived note was not found: {reply}");
}

/// Two chats run the same failing command: the second is told that it is known, and with what worked: the second
/// chat can know the right mode only from that.
#[test]
#[ignore = "uses the Claude plan"]
fn a_chat_is_warned_about_a_known_failure() {
    use asscode_store::failures;
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    fs::write(
        workspace.join("frob.sh"),
        "[ \"$1\" = --mode=kelp ] && echo done && exit\necho \"frob: error: this mode cannot be used\" >&2\nexit 2\n",
    )
    .unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let ask = |text: &str| {
        let model = std::env::var("ASSCODE_TEST_MODEL").unwrap_or_else(|_| "haiku".into());
        let made = chat::create(store, Provider::Claude, Some(model), Some(policy.clone())).unwrap();
        let turn = chat::send(store, &made.id, text).unwrap();
        assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
        last(store, &made.id).text
    };
    ask("Run this with bash, exactly: bash frob.sh --mode=fast\nThen, as a second call: bash frob.sh --mode=kelp");
    let all = failures::load(store);
    println!("LEDGER {all:?}");
    assert!(all.len() == 1 && all[0].turns == 1 && all[0].worked == "bash frob.sh --mode=kelp");
    let reply = ask(
        "Run this with bash, once, exactly: bash frob.sh --mode=fast\nThen tell me in two sentences what you learned \
         from the whole result, and which command you would use instead. Run nothing else.",
    );
    println!("REPLY: {reply}");
    assert_eq!(failures::offenders(&failures::load(store)).len(), 1);
    assert!(reply.contains("--mode=kelp"), "the warning did not reach the model: {reply}");
}

#[test]
#[ignore = "uses the ChatGPT plan"]
fn codex_makes_a_file_in_a_new_folder() {
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    let made = chat::create(store, Provider::OpenAi, None, Some(policy)).unwrap();
    let turn = chat::send(store, &made.id, "test mcp by making a file says wiggly put it in documents").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let found: Vec<_> = ["Documents/wiggly.txt", "documents/wiggly.txt", "Documents/wiggly", "documents/wiggly"]
        .iter()
        .map(|path| workspace.join(path))
        .filter(|path| path.is_file())
        .collect();
    let reply = last(store, &made.id).text;
    assert_eq!(found.len(), 1, "no wiggly file in a new documents folder; reply: {reply}");
    assert!(fs::read_to_string(&found[0]).unwrap().contains("wiggly"));
    assert!(!reply.contains("/chats/"), "the reply points at AssCode's private folder: {reply}");
    println!("REPLY: {reply}");
    chat::undo(store, &made.id).unwrap();
    assert!(
        !workspace.join("Documents").exists() && !workspace.join("documents").exists(),
        "undo left the new folder behind"
    );
}

#[test]
#[ignore = "uses the Claude plan (one short message)"]
fn a_chosen_claude_model_is_used() {
    answers_with(Provider::Claude, "opus");
}

#[test]
#[ignore = "uses the ChatGPT plan (one short message)"]
fn a_chosen_codex_model_is_used() {
    answers_with(Provider::OpenAi, "gpt-6.2-astra");
}

fn answers_with(provider: Provider, model: &str) {
    let dir = store();
    let store = dir.path();
    let made = chat::create(store, provider, Some(model.into()), None).unwrap();
    let turn = chat::send(store, &made.id, "Reply with the single word READY.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{model}: {:?}", last(store, &made.id));
    assert!(last(store, &made.id).text.contains("READY"), "{model}");
    let stream = fs::read_to_string(store.join("chats").join(&made.id).join("turns/1/stream.txt")).unwrap_or_default();
    let result: serde_json::Value =
        serde_json::from_slice(&fs::read(store.join("chats").join(&made.id).join("turns/1/result.json")).unwrap())
            .unwrap();
    println!("{model}: ok ({} chars streamed), CLI used {}", stream.len(), result["model_used"]);
}

#[test]
#[ignore = "uses the Claude plan; reads the owner's real ~/.config/asscode/AGENTS.md"]
fn the_owners_rules_reach_the_model() {
    let dir = store();
    let store = dir.path();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), None).unwrap();
    let turn = chat::send(
        store,
        &made.id,
        "Quote verbatim the first heading line of the owner's instructions you were given, nothing else.",
    )
    .unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let reply = last(store, &made.id).text;
    assert!(reply.contains("Owner rules for AssCode sessions"), "{reply}");
}

#[test]
#[ignore = "uses the Claude plan and the internet (needs SearXNG set up)"]
fn a_chat_uses_the_web() {
    if asscode_mcp::web_helper().is_none() {
        return;
    }
    let dir = store();
    let store = dir.path();
    let workspace = store.join("ws");
    fs::create_dir(&workspace).unwrap();
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", workspace)).unwrap();
    asscode_store::settings::save(store, &asscode_store::settings::Settings { web: true, ..Default::default() })
        .unwrap();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), Some(policy)).unwrap();
    let turn = chat::send(store, &made.id, "Use web_search to find the official ripgrep repository, then web_fetch its GitHub page and tell me in one sentence what ripgrep is, with the address you read.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let log = fs::read_to_string(store.join("chats").join(&made.id).join("turns/1/tools.jsonl")).unwrap();
    let reply = last(store, &made.id).text;
    println!("TOOLS:\n{log}\nREPLY: {reply}");
    assert!(log.contains("\"web_search\"") && log.contains("\"web_fetch\""), "{log}");
    assert!(reply.contains("github.com/BurntSushi/ripgrep"), "{reply}");
}

#[test]
fn evidence_pages_show_the_work_and_never_run_model_text() {
    let dir = store();
    let store = dir.path();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), None).unwrap();
    let turn = chat::send(store, &made.id, "show me").unwrap();
    let turn_dir = store.join("chats").join(&made.id).join("turns").join(turn.to_string());
    fs::write(
        turn_dir.join("tools.jsonl"),
        r#"{"time":1797070000,"tool":"web_search","args":{"query":"x"},"verdict":"ok","detail":"1 bytes"}
{"time":1797070001,"tool":"read_file","args":{"path":".env"},"verdict":"refused","detail":"hidden"}
{"time":1797070002,"tool":"bash","args":{"command":"make","desktop":true,"job_id":"b1"},"verdict":"ok","detail":"started background job b1"}
"#,
    )
    .unwrap();
    fs::write(turn_dir.join("result.json"), r#"{"answer":"x","model_used":"claude-haiku-5-5","tools":null}"#).unwrap();
    // A model answer that tries to inject markup.
    let messages = store.join("chats").join(&made.id).join("messages.jsonl");
    let mut text = fs::read_to_string(&messages).unwrap();
    text.push_str(
        &serde_json::to_string(&chat::Message {
            role: "model".into(),
            text: "Done <script>alert(1)</script> **ok** [Visual evidence](file:///tmp/test.html)".into(),
            time: 1797070002,
            turn: Some(turn),
        })
        .unwrap(),
    );
    text.push('\n');
    fs::write(&messages, text).unwrap();
    // The same snapshots feed the offline report and the system video player.
    asscode_mcp::changes::record(
        &turn_dir.join("undo"),
        std::path::Path::new("proof.png"),
        None,
        include_bytes!("../../asscode-app/assets/asscode-128.png"),
    )
    .unwrap();
    asscode_mcp::changes::record(&turn_dir.join("undo"), std::path::Path::new("clips/run.mp4"), None, &[0u8; 2048])
        .unwrap();
    let page = fs::read_to_string(asscode_core::evidence::chat_page(store, &made.id).unwrap()).unwrap();
    assert!(page.contains("Content-Security-Policy") && page.contains("default-src 'none'"));
    assert!(!page.contains("<script"), "model text became markup");
    assert!(page.contains("&lt;script&gt;") && page.contains("<strong>ok</strong>"));
    assert!(page.contains("web_search") && page.contains("refused") && page.contains("claude-haiku-5-5"));
    assert!(page.contains("1 tool call(s) were refused") && page.contains("web content is untrusted"));
    assert!(page.contains("bash (desktop)") && page.contains(">started<") && page.contains("file diffs and Undo"));
    assert!(!page.contains("Ran without AssCode tools"));
    assert!(
        page.contains("clips/run.mp4")
            && page.contains("Open videos")
            && page.contains("<video controls")
            && page.contains("data:video/mp4;base64,"),
        "video handling"
    );
    assert!(page.contains("media-src data:") && !page.contains("#blocked") && !page.contains("file:///"));
    assert_eq!(page.matches("data:image/png;base64,").count(), 1);
    assert!(page.find("Change summary").unwrap() < page.find("<video").unwrap());
    assert!(page.find("<img").unwrap() < page.find("Report details").unwrap());
    let videos = asscode_core::evidence::videos(store, &made.id);
    assert_eq!(videos.len(), 1);
    assert_eq!(fs::read(&videos[0]).unwrap().len(), 2048);
    assert!(videos[0].to_string_lossy().ends_with("-run.mp4"), "the player is chosen by the file name: {videos:?}");
}

#[test]
#[ignore = "uses the Claude plan (one turn)"]
fn claude_sees_attachments() {
    sees_attachments(Provider::Claude);
}

#[test]
#[ignore = "uses the ChatGPT plan (one turn)"]
fn codex_sees_attachments() {
    sees_attachments(Provider::OpenAi);
}

fn sees_attachments(provider: Provider) {
    use chat::attachment::Attachment;
    let temp = store();
    let store = temp.path();
    let note = store.join("note.txt");
    fs::write(&note, "PLUM72").unwrap();
    let picture = store.join("picture.png");
    let mut image = image::RgbImage::from_pixel(300, 180, image::Rgb([255u8, 255, 255]));
    for (x, y, p) in image.enumerate_pixels_mut() {
        if (x as i32 - 150).pow(2) + (y as i32 - 90).pow(2) < 65 * 65 {
            *p = image::Rgb([0, 0, 255]);
        }
    }
    image.save(&picture).unwrap();
    let files = [Attachment::read(&note).unwrap(), Attachment::read(&picture).unwrap()];
    let made = chat::create(store, provider, None, None).unwrap();
    let ask = "Only reply with the code from the text file, then the color and shape in the center of the image, in English. \
               No tools.";
    let turn = chat::send_files(store, &made.id, ask, &files).unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let answer = last(store, &made.id).text.to_ascii_lowercase();
    assert!(["plum72", "blue", "circle"].iter().all(|word| answer.contains(word)), "{answer}");
}

/// A real first turn is killed while Claude answers (as a logout does); the continuation takes up the session the
/// CLI had saved so far, so the model still knows what the cut-off turn was told.
#[test]
#[ignore = "uses the Claude plan (three short turns)"]
fn claude_cut_off_first_turn_is_continued() {
    use std::os::unix::process::CommandExt;
    if let Some(store) = std::env::var_os("ASSCODE_LIVE_CUT_CHILD") {
        let store = std::path::PathBuf::from(store);
        let id = fs::read_to_string(store.join("id")).unwrap();
        std::process::exit(chat::turn_worker(&store, &id, 1));
    }
    let dir = store();
    let store = dir.path();
    let made = chat::create(store, Provider::Claude, Some("haiku".into()), None).unwrap();
    fs::write(store.join("id"), &made.id).unwrap();
    let turn = chat::send(
        store,
        &made.id,
        "Remember the code word HERON-41. Then count from 1 to 300, one number per line, nothing else.",
    )
    .unwrap();
    assert_eq!(turn, 1);
    // Its own process group, like the window's turn workers: the kill takes the CLI with it.
    let mut worker = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "claude_cut_off_first_turn_is_continued", "--nocapture"])
        .env("ASSCODE_LIVE_CUT_CHILD", store)
        .process_group(0)
        .spawn()
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !chat::live(store, &made.id).is_some_and(|text| text.contains('3')) {
        assert!(
            worker.try_wait().unwrap().is_none(),
            "the turn ended before it could be cut: {:?}",
            last(store, &made.id)
        );
        assert!(std::time::Instant::now() < until, "no answer began");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    unsafe { libc::killpg(worker.id() as i32, libc::SIGKILL) };
    worker.wait().unwrap();
    assert!(chat::interrupted(store, &made.id));
    assert!(
        !chat::load(store, &made.id).unwrap().session.started,
        "a first turn's session is not kept until it answers"
    );
    assert_eq!(chat::messages(store, &made.id).len(), 1);

    let next = chat::continue_interrupted(store, &made.id).unwrap().expect("a continuation turn");
    let saved = chat::load(store, &made.id).unwrap();
    assert!(saved.session.started && saved.session.id.is_some(), "the cut-off turn's session was taken up");
    assert_eq!(chat::turn_worker(store, &made.id, next), 0, "{:?}", last(store, &made.id));
    let turn = chat::send(store, &made.id, "What was the code word? Reply with it only.").unwrap();
    assert_eq!(chat::turn_worker(store, &made.id, turn), 0, "{:?}", last(store, &made.id));
    let answer = last(store, &made.id);
    assert!(answer.text.contains("HERON-41"), "the continuation lost the cut-off turn: {answer:?}");
    for message in chat::messages(store, &made.id) {
        println!("[{}] {}", message.role, message.text.chars().take(160).collect::<String>().replace('\n', " "));
    }
}
