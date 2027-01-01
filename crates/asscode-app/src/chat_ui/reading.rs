//! A chat as it is on disk, turned into the blocks the conversation view shows: who said what, and the model's text and
//! tool calls in the order they happened.
use super::*;

/// One piece of the conversation view.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Block {
    /// A speaker ("You", "Claude", "Claude (answering)").
    Name(String),
    Speaker(String, String),
    Text(String),
    Literal(String),
    /// A tool call. The page shows these in the tool tree (`tool_tree::split`), never in the conversation.
    Tool {
        key: String,
        title: String,
        detail: String,
    },
}

/// The short line a tool call is shown with: the tool and what it worked on.
fn tool_title(name: &str, args: &serde_json::Value) -> String {
    let field = |key: &str| args[key].as_str().map(|value| value.lines().next().unwrap_or_default().to_owned());
    let what = match name {
        "bash" => field("command")
            .map(|command| if args["background"] == true { format!("{command}  (background)") } else { command }),
        "search_files" => field("pattern").map(|pattern| match field("glob") {
            Some(glob) => format!("{pattern}  in {glob}"),
            None => pattern,
        }),
        "find_files" => field("glob"),
        "web_search" | "recall" => field("query"),
        "web_fetch" => field("url"),
        "ask_owner" => field("question").or_else(|| {
            let several = args["questions"].as_array()?;
            Some(format!("{} decisions: {}", several.len(), several.first()?["question"].as_str()?))
        }),
        "remember" => field("note"),
        "tell_owner" => field("message"),
        "shared_context" => field("action")
            .map(|action| format!("{action}  {}", field("query").or_else(|| field("id")).unwrap_or_default())),
        "run_command" => field("name"),
        "bash_job" => field("id").map(|id| format!("{id} {}", field("action").unwrap_or_default())),
        _ => field("path"),
    }
    .unwrap_or_default();
    let what: String =
        if what.chars().count() > 90 { format!("{}…", what.chars().take(90).collect::<String>()) } else { what };
    let context = match (name, args["desktop"].as_bool(), args["ram_scope"].as_str()) {
        ("bash", Some(true), _) => " (desktop)",
        ("bash", _, Some("vm")) => " (KVM sandbox)",
        ("bash", _, Some("build" | "small")) => " (RAM sandbox)",
        _ => "",
    };
    format!("{name}{context}  {what}")
}

/// The instruction files a turn was given, as a row of the tool tree: on the first turn, and again when they changed.
fn loaded_files(store: &Path, chat_id: &str, turn: u32) -> Option<Block> {
    let report = |turn: u32| {
        let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
        let bytes = std::fs::read(dir.join(asscode_providers::CONTEXT_REPORT)).ok()?;
        serde_json::from_slice::<asscode_context::read::Report>(&bytes).ok()
    };
    let now = report(turn)?;
    let empty = now.loaded.is_empty() && now.skipped.is_empty();
    if empty || (turn > 1 && report(turn - 1).as_ref() == Some(&now)) {
        return None;
    }
    let mut title = format!("instructions  {} file(s) loaded", now.loaded.len());
    if !now.skipped.is_empty() {
        title.push_str(&format!(", {} not loaded", now.skipped.len()));
    }
    Some(Block::Tool { key: format!("{chat_id}:{turn}:context"), title, detail: now.describe() })
}

/// A turn as it happened: the model's text with its tool calls in place (from the turn's stream), each call matched
/// to its outcome in the turn's tool log.
fn turn_blocks(store: &Path, chat_id: &str, turn: u32, running: bool) -> Option<Vec<Block>> {
    let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
    let stream = std::fs::read_to_string(dir.join("stream.txt")).ok()?;
    let mut outcomes: Vec<Option<serde_json::Value>> = std::fs::read_to_string(dir.join("tools.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).ok())
        .collect();
    let mut blocks: Vec<Block> = loaded_files(store, chat_id, turn).into_iter().collect();
    let mut text = String::new();
    let mut index = 0;
    for line in stream.split('\n') {
        let marker = line.strip_prefix("[tool: ").and_then(|rest| rest.strip_suffix(']'));
        let Some(marker) = marker else {
            text.push_str(line);
            text.push('\n');
            continue;
        };
        if !text.trim().is_empty() {
            blocks.push(Block::Text(text.trim().to_owned()));
        }
        text.clear();
        let (name, args) = marker.split_once(' ').unwrap_or((marker, "{}"));
        let args: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
        // Parallel commands may finish in a different order. Match Bash by command and mode, jobs by id.
        let wanted: Option<String> = args["command"].as_str().map(|command| command.chars().take(500).collect());
        let outcome = outcomes
            .iter_mut()
            .find(|entry| {
                entry.as_ref().is_some_and(|entry| {
                    if entry["tool"] != name {
                        return false;
                    }
                    let recorded = &entry["args"];
                    match name {
                        "bash" => {
                            (args["desktop"] == true) == (recorded["desktop"] == true)
                                && args["ram_scope"] == recorded["ram_scope"]
                                && wanted.as_deref().is_some_and(|command| recorded["command"] == command)
                        }
                        "bash_job" => {
                            args["id"].as_str().unwrap_or_default() == recorded["id"].as_str().unwrap_or_default()
                                && args["action"] == recorded["action"]
                        }
                        _ => true,
                    }
                })
            })
            .and_then(Option::take);
        let (mark, result) = match &outcome {
            Some(entry) => {
                let verdict = asscode_mcp::checks::display_verdict(entry);
                let mark = match verdict {
                    "ok" => "✓",
                    "pending" | "started" | "running" | "stop requested" => "…",
                    "external" | "no stop sent" => "–",
                    _ => "✗",
                };
                (mark, format!("{verdict}: {}", entry["detail"].as_str().unwrap_or_default()))
            }
            None if running => ("…", "waiting for a result".to_owned()),
            None => ("?", "no matching tool result recorded".to_owned()),
        };
        let arguments = match (name, args["command"].as_str()) {
            ("bash", Some(command)) => command.to_owned(),
            _ => serde_json::to_string_pretty(&args).unwrap_or_default(),
        };
        blocks.push(Block::Tool {
            key: format!("{chat_id}:{turn}:{index}"),
            title: format!("{}  {mark}", tool_title(name, &args)),
            detail: if result.is_empty() { arguments } else { format!("{arguments}\n\n→ {result}") },
        });
        index += 1;
    }
    if !text.trim().is_empty() {
        blocks.push(Block::Text(text.trim().to_owned()));
    }
    Some(blocks)
}

/// When a file last changed and how long it is; None while there is no such file.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What the conversation is made of, as it was last read. A long chat is megabytes of text and tool results: only
/// what changed is read again, and nothing at all while nobody writes.
#[derive(Default)]
pub(super) struct Reading {
    chat: String,
    files: Vec<Stamp>,
    turns: HashMap<u32, Turn>,
}

/// A turn as it was read: its files then, whether it was running, and what it showed.
type Turn = (Vec<Stamp>, bool, Option<Vec<Block>>);

impl Reading {
    /// The conversation, or None when it is as it was the last time.
    pub(super) fn read(&mut self, store: &Path, chat: &chat::Chat) -> Option<Vec<Block>> {
        if self.chat != chat.id {
            *self = Self { chat: chat.id.clone(), ..Self::default() };
        }
        let folder = store.join("chats").join(&chat.id);
        let running = chat::running(store, &chat.id).is_some();
        let mut files = vec![running.then_some((std::time::UNIX_EPOCH, 0))];
        files.extend(["messages.jsonl", "chat.json"].map(|name| stamp(&folder.join(name))));
        for (_, dir) in chat::turns(store, &chat.id) {
            // With the length first, so that a turn more or less never looks the same.
            files.extend(
                ["stream.txt", "tools.jsonl", asscode_providers::CONTEXT_REPORT, asscode_providers::CHECKING]
                    .into_iter()
                    .chain(["speaker.json", "invocation.txt", "result.json"])
                    .map(|name| stamp(&dir.join(name))),
            );
        }
        if files == self.files {
            return None;
        }
        self.files = files;
        Some(render(store, chat, self))
    }

    /// One turn's text and tool calls, read again only when its own files changed.
    fn turn(&mut self, store: &Path, chat_id: &str, turn: u32, running: bool) -> Option<Vec<Block>> {
        let dir = store.join("chats").join(chat_id).join("turns").join(turn.to_string());
        let files: Vec<Stamp> = ["stream.txt", "tools.jsonl", asscode_providers::CONTEXT_REPORT]
            .iter()
            .map(|name| stamp(&dir.join(name)))
            .collect();
        if let Some((then, was_running, blocks)) = self.turns.get(&turn)
            && *then == files
            && *was_running == running
        {
            return blocks.clone();
        }
        let blocks = turn_blocks(store, chat_id, turn, running);
        self.turns.insert(turn, (files, running, blocks.clone()));
        blocks
    }
}

/// How much of a conversation is laid out at once, in bytes of text (every block counts as 200 more). The rest is a
/// press on "Show earlier messages" away.
pub(super) const ROOM: usize = 48 * 1024;

pub(super) fn weight(block: &Block) -> usize {
    200 + match block {
        Block::Name(text) | Block::Speaker(text, _) | Block::Text(text) | Block::Literal(text) => text.len(),
        Block::Tool { .. } => 0,
    }
}

/// Where to start so that about `ROOM` is shown up to the end: at a message, unless that one alone is far too long.
pub(super) fn window_start(talk: &[Block]) -> usize {
    let (mut start, mut size) = (talk.len(), 0);
    while start > 0 && size < ROOM {
        start -= 1;
        size += weight(&talk[start]);
    }
    let speaks = |block: &Block| matches!(block, Block::Name(_) | Block::Speaker(..));
    let mut message = start;
    while message > 0 && !speaks(&talk[message]) && size < ROOM * 2 {
        message -= 1;
        size += weight(&talk[message]);
    }
    match talk.get(message) {
        Some(block) if !speaks(block) => {
            // What the owner wrote is one block: its name comes along.
            if matches!(talk[start], Block::Literal(_)) { start.saturating_sub(1) } else { start }
        }
        _ => message,
    }
}

/// Who said what, and the model's tool calls where they happened.
fn render(store: &Path, chat: &chat::Chat, reading: &mut Reading) -> Vec<Block> {
    let model = provider_name(chat.provider);
    let mut blocks = Vec::new();
    for message in chat::messages(store, &chat.id) {
        let name = match message.role.as_str() {
            "you" => "You",
            "steer" => "You · correction",
            "model" => model,
            "cut" => "Answer so far (cut off)",
            _ => "AssCode",
        };
        debug_assert_eq!(is_owner(name), matches!(message.role.as_str(), "you" | "steer"));
        if message.role == "model"
            && let Some(n) = message.turn
        {
            let (p, role, tip) = chat::review::speaker(store, chat, n);
            blocks.push(Block::Speaker(format!("{} · Agent {}", reviewer::title(p), role + 1), tip));
        } else {
            blocks.push(Block::Name(name.to_owned()));
        }
        // A model's answer is shown as the turn happened (text and tool calls in order); the saved answer is the end
        // of that stream. Older turns without a stream show the answer alone.
        let turn = message
            .turn
            .filter(|_| message.role == "model")
            .and_then(|turn| reading.turn(store, &chat.id, turn, false));
        match turn {
            Some(turn) => {
                let streamed: String = turn
                    .iter()
                    .filter_map(|block| if let Block::Text(text) = block { Some(text.as_str()) } else { None })
                    .collect();
                let answer = message.text.trim();
                let start: String = answer.chars().take(200).collect();
                blocks.extend(turn);
                if !answer.is_empty() && !streamed.contains(start.trim()) {
                    blocks.push(Block::Text(answer.to_owned()));
                }
            }
            None if message.role == "model" => blocks.push(Block::Text(message.text.clone())),
            None => blocks.push(Block::Literal(message.text.trim_end().to_owned())),
        }
    }
    // The answer being written looks exactly as it will when finished (the "answering" note is next to Send), so
    // nothing is redrawn when the turn ends.
    if chat::running(store, &chat.id).is_some() {
        let last = chat::turns(store, &chat.id).pop();
        // Before the first answer of a new version: what it is waiting for.
        if let Some(note) =
            last.as_ref().and_then(|(_, dir)| std::fs::read_to_string(dir.join(asscode_providers::CHECKING)).ok())
        {
            blocks.push(Block::Name("AssCode".to_owned()));
            blocks.push(Block::Text(note));
        }
        let live =
            last.as_ref().and_then(|(number, _)| reading.turn(store, &chat.id, *number, true)).unwrap_or_default();
        if !live.is_empty() {
            if let Some((n, _)) = last {
                let (p, role, tip) = chat::review::speaker(store, chat, n);
                blocks.push(Block::Speaker(format!("{} · Agent {}", reviewer::title(p), role + 1), tip));
            }
            blocks.extend(live);
        }
    }
    blocks
}

/// The names over what the owner wrote.
pub(super) fn is_owner(name: &str) -> bool {
    matches!(name, "You" | "You · correction")
}

#[cfg(test)]
mod tests {
    use super::*;
    use asscode_context::read::{LoadedFile, Report};

    #[test]
    fn a_long_conversation_is_laid_out_from_a_message_near_its_end() {
        assert_eq!(window_start(&[]), 0);
        let mut talk = Vec::new();
        for n in 0..100 {
            talk.push(Block::Name(format!("You {n}")));
            talk.push(Block::Text("x".repeat(4000)));
        }
        assert_eq!(window_start(&talk[..4]), 0, "a short chat is shown whole");
        let first = window_start(&talk);
        assert!((170..190).contains(&first) && matches!(talk[first], Block::Name(_)), "{first}");
        let earlier = window_start(&talk[..first]);
        assert!(earlier < first && matches!(talk[earlier], Block::Name(_)));
        // One endless answer is not laid out whole either.
        let mut long = vec![Block::Name("Claude".into())];
        long.extend((0..500).map(|_| Block::Text("y".repeat(1000))));
        assert!(window_start(&long) > 400);
    }

    #[test]
    fn a_message_too_long_to_lay_out_whole_keeps_its_name() {
        let talk = [
            Block::Name("You".into()),
            Block::Literal("x".repeat(ROOM * 3)),
            Block::Name("Claude".into()),
            Block::Text("answer".into()),
        ];
        assert_eq!(window_start(&talk), 0);
    }

    #[test]
    fn a_conversation_is_read_again_only_when_something_was_written() {
        let store = tempfile::tempdir().unwrap();
        let made = chat::create(store.path(), Provider::Claude, None, None).unwrap();
        let dir = store.path().join("chats").join(&made.id);
        std::fs::create_dir_all(dir.join("turns/1")).unwrap();
        std::fs::write(dir.join("turns/1/stream.txt"), "One.").unwrap();
        let said = |text: &str, turn| {
            serde_json::to_string(&chat::Message { role: "model".into(), text: text.into(), time: 0, turn }).unwrap()
                + "\n"
        };
        std::fs::write(dir.join("messages.jsonl"), said("One.", Some(1))).unwrap();
        let mut reading = Reading::default();
        let has = |blocks: Option<Vec<Block>>, text: &str| blocks.unwrap().contains(&Block::Text(text.into()));
        assert!(has(reading.read(store.path(), &made), "One."));
        assert!(reading.read(store.path(), &made).is_none(), "nothing new");
        std::fs::write(dir.join("turns/1/stream.txt"), "One, corrected.").unwrap();
        assert!(has(reading.read(store.path(), &made), "One, corrected."));
        std::fs::write(dir.join("messages.jsonl"), said("One.", Some(1)) + &said("Two.", None)).unwrap();
        assert!(has(reading.read(store.path(), &made), "Two."));
        assert!(reading.read(store.path(), &made).is_none());
    }

    #[test]
    fn overlapping_calls_keep_their_own_desktop_and_sandbox_results() {
        let store = tempfile::tempdir().unwrap();
        let dir = store.path().join("chats/c/turns/1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("stream.txt"),
            r#"[tool: bash {"command":"make","desktop":true,"background":true}]
[tool: bash {"command":"make"}]"#,
        )
        .unwrap();
        std::fs::write(dir.join("tools.jsonl"), r#"{"tool":"bash","args":{"command":"make"},"verdict":"failed","detail":"exit status 7"}
{"tool":"bash","args":{"command":"make","desktop":true,"job_id":"b1"},"verdict":"ok","detail":"started background job b1"}"#).unwrap();
        let blocks = turn_blocks(store.path(), "c", 1, false).unwrap();
        let [Block::Tool { title, detail, .. }, Block::Tool { title: other, detail: result, .. }] = blocks.as_slice()
        else {
            panic!("{blocks:?}")
        };
        assert!(title.contains("desktop") && title.ends_with('…') && detail.contains("job b1"));
        assert!(!other.contains("desktop") && other.ends_with('✗') && result.contains("exit status 7"));
    }

    #[test]
    fn a_chat_shows_its_loaded_files_once_and_again_when_they_change() {
        let store = tempfile::tempdir().unwrap();
        let write = |turn: u32, files: &[&str]| {
            let dir = store.path().join(format!("chats/c/turns/{turn}"));
            std::fs::create_dir_all(&dir).unwrap();
            let mut report = Report::default();
            for file in files {
                report.loaded.push(LoadedFile { source: "Codex CLI".into(), path: file.into(), bytes: 9 });
            }
            report.skip("Cursor", Path::new("/x/.cursor"), "the folder is missing");
            std::fs::write(dir.join(asscode_providers::CONTEXT_REPORT), serde_json::to_vec(&report).unwrap()).unwrap();
            std::fs::write(dir.join("stream.txt"), "Hello.").unwrap();
        };
        write(1, &["/x/AGENTS.md"]);
        write(2, &["/x/AGENTS.md"]);
        write(3, &[]);
        let first = turn_blocks(store.path(), "c", 1, false).unwrap();
        let Block::Tool { title, detail, .. } = &first[0] else { panic!("{first:?}") };
        assert_eq!(title, "instructions  1 file(s) loaded, 1 not loaded");
        assert!(detail.contains("1. Codex CLI: /x/AGENTS.md") && detail.contains("the folder is missing"));
        assert_eq!(turn_blocks(store.path(), "c", 2, false).unwrap(), [Block::Text("Hello.".into())]);
        assert_eq!(turn_blocks(store.path(), "c", 3, false).unwrap().len(), 2, "the files changed");
    }
}
