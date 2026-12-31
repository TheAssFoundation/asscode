//! Chats: conversations with one provider that keep the CLI's own session, so the model remembers. Each message is
//! a turn run in its own process through the same gates as jobs (qualification, plan limits, tools, undo).
//!
//! Layout: `STORE/chats/<id>/chat.json`, `messages.jsonl`, `workdir/` (the CLI's working folder, where it files the
//! session), `turns/<n>/` (prompt, stream, tool log, checkpoints) and `running` (the turn worker's pid and start time
//! while busy; left behind by a worker that was killed, which is how a cut-off turn is recognised).
pub mod attachment;
pub mod review;
mod title;
use crate::finish;
use anyhow::{Context, Result, bail, ensure};
use asscode_mcp::updates;
use asscode_providers::{Job, Provider, Session, Stop, ToolAccess};
use attachment::Attachment;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Chat {
    #[serde(default)]
    pub agents: Vec<review::Agent>,
    #[serde(default)]
    pub active: u32,
    pub id: String,
    pub title: String,
    /// How many of the owner's messages there were when the chat was last named; 0 = not named yet.
    #[serde(default)]
    pub titled: usize,
    pub provider: Provider,
    pub model: Option<String>,
    /// The policy whose workspace the tools work in; None = no tools.
    pub policy: Option<PathBuf>,
    #[serde(default)]
    pub session: Session,
    /// What this chat continues (an earlier job's request and answer), given with the first message.
    #[serde(default)]
    pub context: Option<String>,
    pub created: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Message {
    /// "you", "steer", "model", "error" or "cut" (what the model had written of an answer that was cut off).
    pub role: String,
    pub text: String,
    pub time: u64,
    #[serde(default)]
    pub turn: Option<u32>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

fn root(store: &Path) -> PathBuf {
    store.join("chats")
}

pub fn dir(store: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "bad chat id"
    );
    Ok(root(store).join(id))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    Ok(asscode_store::storage::write_atomic(path, bytes)?)
}

pub fn create(store: &Path, provider: Provider, model: Option<String>, policy: Option<PathBuf>) -> Result<Chat> {
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let chat = Chat {
        agents: Vec::new(),
        active: 0,
        id: format!("chat-{time}"),
        title: "New chat".into(),
        titled: 0,
        provider,
        model: model.filter(|model| !model.is_empty() && model != "default"),
        policy,
        session: Session::default(),
        context: None,
        created: now(),
        updated: now(),
    };
    let dir = dir(store, &chat.id)?;
    fs::create_dir_all(root(store))?;
    fs::create_dir(&dir)?;
    fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    save(store, &chat)?;
    Ok(chat)
}

pub fn save(store: &Path, chat: &Chat) -> Result<()> {
    write_atomic(&dir(store, &chat.id)?.join("chat.json"), &serde_json::to_vec_pretty(chat)?)
}

pub fn load(store: &Path, id: &str) -> Result<Chat> {
    serde_json::from_slice(&fs::read(dir(store, id)?.join("chat.json")).context("no such chat")?)
        .context("damaged chat")
}

/// Every chat, most recently used first.
pub fn list(store: &Path) -> Vec<Chat> {
    let mut chats: Vec<Chat> = fs::read_dir(root(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path().join("chat.json")).ok()?).ok())
        .collect();
    chats.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
    chats
}

pub fn messages(store: &Path, id: &str) -> Vec<Message> {
    let Ok(dir) = dir(store, id) else { return vec![] };
    let Ok(file) = File::open(dir.join("messages.jsonl")) else { return vec![] };
    BufReader::new(file)
        .lines()
        .map_while(|line| line.ok())
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// A note from AssCode itself in the conversation (for example "stopped by you").
pub fn note(store: &Path, id: &str, text: &str) -> Result<()> {
    append(store, id, &Message { role: "error".into(), text: text.into(), time: now(), turn: None })
}

/// Which chats are open as tabs, in order (`chats/open.json`).
pub fn open_tabs(store: &Path) -> Vec<String> {
    fs::read(root(store).join("open.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| load(store, id).is_ok())
        .collect()
}

pub fn save_focus(store: &Path, id: Option<&str>) -> Result<()> {
    write_atomic(&root(store).join("focus"), id.unwrap_or("closed").as_bytes())
}

pub fn focus(store: &Path) -> Option<String> {
    fs::read_to_string(root(store).join("focus")).ok()
}

pub fn save_tabs(store: &Path, ids: &[String]) -> Result<()> {
    fs::create_dir_all(root(store))?;
    write_atomic(&root(store).join("open.json"), &serde_json::to_vec(ids)?)
}

fn append(store: &Path, id: &str, message: &Message) -> Result<()> {
    // One write per message; a line torn by a crash is closed first so it cannot swallow this one, and the message
    // is on disk before anything is built on it.
    asscode_mcp::journal::append_line(&dir(store, id)?.join("messages.jsonl"), &serde_json::to_string(message)?, true)?;
    Ok(())
}

/// When a process started, in clock ticks since boot (field 22 of `/proc/PID/stat`). None when it is gone or only
/// waits to be reaped.
fn started_at(pid: i32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

/// What the `running` file says: the worker's pid and when that process started. Files written before 1.0.31 hold
/// the pid alone.
fn marker(store: &Path, id: &str) -> Option<(i32, Option<u64>)> {
    let text = fs::read_to_string(dir(store, id).ok()?.join("running")).ok()?;
    let mut words = text.split_whitespace();
    Some((words.next()?.parse().ok()?, words.next().and_then(|word| word.parse().ok())))
}

/// The pid of the turn worker while a turn runs. A file left by a worker that is gone is ignored, also when another
/// process has its number by now (after a new login the numbers start over).
pub fn running(store: &Path, id: &str) -> Option<i32> {
    let (pid, started) = marker(store, id)?;
    let alive = match started {
        Some(started) => started_at(pid) == Some(started),
        None => (unsafe { libc::kill(pid, 0) }) == 0,
    };
    alive.then_some(pid)
}

/// A turn of this chat was cut off: its worker is gone without having written an answer, a refusal or a failure
/// (the session ended under it, or it was killed). A turn the owner stopped does not count (see [`stopped`]).
pub fn interrupted(store: &Path, id: &str) -> bool {
    // A file without a start time is from 1.0.30 or older, which left one behind for every stopped turn: never
    // taken as cut off.
    marker(store, id).is_some_and(|(_, started)| started.is_some()) && running(store, id).is_none()
}

/// Every chat with a cut-off turn.
pub fn interrupted_chats(store: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(root(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| interrupted(store, id))
        .collect();
    ids.sort();
    ids
}

/// The owner stopped the turn (its worker has been ended by the caller): say so, and leave nothing behind that
/// would make it look cut off.
pub fn stopped(store: &Path, id: &str) -> Result<()> {
    let _guard = inbox_lock(&dir(store, id)?)?;
    let _ = fs::remove_file(dir(store, id)?.join("running"));
    let _ = fs::remove_file(dir(store, id)?.join(CONTINUED));
    note(store, id, "Stopped by you.")
}

/// How often in a row a cut-off turn is continued without the owner. An answer in between starts the count again.
pub const MAX_CONTINUES: u32 = 3;
/// File in the chat's folder: how many continuations there have been since the last answer.
const CONTINUED: &str = "continued";
/// File in a turn's folder: the Claude session that turn began (a first turn's session is otherwise only kept
/// once the turn has answered).
const SESSION_BEGUN: &str = "session-begun";

/// Continue a cut-off turn: note it in the conversation and prepare a turn that tells the model what happened and
/// to carry on. Returns that turn's number for the caller to run; None when nothing was cut off or the limit of
/// [`MAX_CONTINUES`] is reached (then a note says so). Safe to call from several windows: one of them gets the turn.
pub fn continue_interrupted(store: &Path, id: &str) -> Result<Option<u32>> {
    let path = dir(store, id)?;
    let number = {
        let _guard = inbox_lock(&path)?;
        if !interrupted(store, id) {
            return Ok(None);
        }
        fs::remove_file(path.join("running"))?;
        let done: u32 = fs::read_to_string(path.join(CONTINUED)).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
        if done >= MAX_CONTINUES {
            let _ = fs::remove_file(path.join(CONTINUED));
            note(
                store,
                id,
                &format!(
                    "Cut off again. It was continued {MAX_CONTINUES} times in a row without an answer, so it is not \
                     continued by itself any more. Send a message to go on."
                ),
            )?;
            return Ok(None);
        }
        let Some((cut, turn)) = turns(store, id).pop() else { return Ok(None) };
        let mut chat = load(store, id)?;
        // A first turn's session: the CLI has saved what it did so far, so the continuation can have it.
        if chat.provider == Provider::Claude
            && !chat.session.started
            && !chat.session.fork
            && let Ok(session) = fs::read_to_string(turn.join(SESSION_BEGUN))
            && asscode_providers::claude_session_saved(session.trim())
        {
            chat.session.id = Some(session.trim().to_owned());
            chat.session.started = true;
            save(store, &chat)?;
        }
        write_atomic(&path.join(CONTINUED), (done + 1).to_string().as_bytes())?;
        // What the model had written so far stays in the conversation, marked, and goes back to the model.
        let partial = fs::read_to_string(turn.join("stream.txt")).unwrap_or_default();
        let partial = partial.trim_end();
        if !partial.is_empty() {
            append(
                store,
                id,
                &Message {
                    role: "cut".into(),
                    text: format!("{partial}\n\n[cut off here: the session ended]"),
                    time: now(),
                    turn: Some(cut),
                },
            )?;
        }
        // Which tool calls had finished, which were in flight, and what became of those (never a guess).
        let calls = asscode_mcp::journal::report(&turn);
        note(
            store,
            id,
            &format!(
                "Cut off: this answer was still being written when AssCode's session ended (logout, restart or a \
                 crash). Continuing by itself ({} of {MAX_CONTINUES}).",
                done + 1
            ),
        )?;
        let asked = messages(store, id)
            .into_iter()
            .rev()
            .find(|message| message.role == "you")
            .map(|message| message.text.chars().take(20_000).collect::<String>())
            .unwrap_or_default();
        let prompt = format!(
            "[AssCode, automatic] Your previous turn (turn {cut}) was cut off before you finished: the owner's desktop \
             session ended under it (logout, restart or a crash). This is an automatic continuation, not a new request.\n\
             - What you had written to disk is still there. The processes, sandboxes, background jobs and private \
             /tmp folders of that turn are gone.\n\
             - The step that was running when the cut came may be half done. Look at the real state first (the files, \
             git status, the project's BACKLOG.md and SESSION.md, installed versions, job lists) and do not repeat a \
             side effect before checking whether it already happened.\n\
             - {}\n\
             - Then carry on with the interrupted work until it is finished and report as usual, saying what the cut \
             cost, if anything.\n\nThe owner's message you were working on:\n\n{asked}",
            updates::RULES_FIRST
        );
        let mut prompt = prompt;
        if !calls.is_empty() {
            prompt.push_str(&format!(
                "\n\n{calls}Rules for these: a call marked repeatable may simply be run again. One marked landed must not \
                 be repeated. One marked not landed may be done again. For one marked unknown or partly, look at the \
                 real state first; if you cannot tell and doing it twice could do harm, ask the owner with ask_owner."
            ));
        }
        if !partial.is_empty() {
            let tail: String = {
                let chars: Vec<char> = partial.chars().collect();
                chars[chars.len().saturating_sub(6000)..].iter().collect()
            };
            prompt.push_str(&format!(
                "\n\nWhat you had written of your answer when the cut came (the owner sees it, marked as cut off). \
                 Continue from there instead of starting over. A tool request you were writing at that moment was \
                 never run:\n\n{tail}"
            ));
        }
        prepare_turn(store, id, &prompt, &[], true)?
    };
    Ok(Some(number))
}

/// A chat's turns (number, folder), oldest first.
pub fn turns(store: &Path, id: &str) -> Vec<(u32, PathBuf)> {
    let Ok(dir) = dir(store, id) else { return vec![] };
    let mut turns: Vec<(u32, PathBuf)> = fs::read_dir(dir.join("turns"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().to_str()?.parse().ok()?, entry.path())))
        .collect();
    turns.sort();
    turns
}

pub fn steer(store: &Path, id: &str, text: &str) -> Result<()> {
    ensure!(running(store, id).is_some(), "the turn just ended; send a new message");
    let (turn, dir) = turns(store, id).pop().context("no current turn")?;
    updates::steer(&dir, text)?;
    append(store, id, &Message { role: "steer".into(), text: text.trim().into(), time: now(), turn: Some(turn) })
}

// Serialize acceptance with the worker's final queue check. Never hold this
// lock while waiting on a provider. Each run owns only its own follow-ups.
fn inbox_lock(chat: &Path) -> Result<File> {
    let lock = File::open(chat)?;
    lock.lock()?;
    Ok(lock)
}

fn queued(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let mut files = fs::read_dir(path)?.map(|e| e.map(|v| v.path())).collect::<std::io::Result<Vec<_>>>()?;
    files.retain(|p| p.extension().is_some_and(|e| e == "json" || e == "sending"));
    files.sort();
    Ok(files)
}

fn queued_for(path: &Path, first: u32, last: u32) -> bool {
    path.extension().is_some_and(|e| e == "json")
        && path
            .file_stem()
            .and_then(|name| name.to_str()?.split_once('-')?.1.parse::<u32>().ok())
            .is_some_and(|source| (first..=last).contains(&source))
}

/// None means the worker already finished. Use the normal send path then.
pub fn submit_busy(store: &Path, id: &str, text: &str, files: &[Attachment]) -> Result<Option<&'static str>> {
    let path = dir(store, id)?;
    let _lock = inbox_lock(&path)?;
    if running(store, id).is_none() {
        return Ok(None);
    }
    let turn = turns(store, id).last().context("no active turn")?.0;
    let inbox = path.join("follow-ups");
    // Every message waits for this answer to finish. Nothing is put into a running answer or a tool result.
    let waiting = queued(&inbox)?;
    let _ = displayed_message(text, files)?;
    attachment::validate(files, load(store, id)?.provider)?;
    fs::create_dir_all(&inbox)?;
    let seq =
        waiting.last().and_then(|p| p.file_stem()?.to_str()?.split('-').next()?.parse::<u64>().ok()).unwrap_or(0) + 1;
    attachment::save_snapshot(&inbox.join(format!("{seq:020}-{turn}.json")), text, files)?;
    Ok(Some("Queued for automatic follow-up after this answer."))
}

pub fn queued_count(store: &Path, id: &str) -> Result<usize> {
    Ok(queued(&dir(store, id)?.join("follow-ups"))?.len())
}

pub fn recover_queued(store: &Path, id: &str) -> Result<(String, Vec<Attachment>)> {
    let path = dir(store, id)?;
    let _lock = inbox_lock(&path)?;
    ensure!(running(store, id).is_none(), "Wait until the chat stops");
    let file = queued(&path.join("follow-ups"))?.into_iter().next().context("No queued message")?;
    let (text, files) = attachment::load_snapshot(&file)?;
    attachment::save_draft(store, Some(id), &text, &files)?;
    fs::remove_file(file)?;
    Ok((text, files))
}

pub fn delivery(store: &Path, id: &str) -> Option<&'static str> {
    let turns = turns(store, id);
    let (_, latest) = turns.last()?;
    if turns.iter().rev().skip(1).any(|(_, dir)| !updates::pending(dir).is_empty()) {
        return Some("Correction pending from a previous turn.");
    }
    updates::status(latest)
}

/// Record the owner's message and prepare its turn; the caller then starts `turn_worker` for the returned number.
pub fn send(store: &Path, id: &str, text: &str) -> Result<u32> {
    send_files(store, id, text, &[])
}

pub fn send_files(store: &Path, id: &str, text: &str, files: &[Attachment]) -> Result<u32> {
    let _guard = inbox_lock(&dir(store, id)?)?;
    ensure!(running(store, id).is_none(), "the model is still answering the last message");
    finish::owner_wrote(store, id);
    prepare_turn(store, id, text, files, false)
}

fn displayed_message(text: &str, files: &[Attachment]) -> Result<String> {
    let text = text.trim();
    ensure!(!text.is_empty() || !files.is_empty(), "type a message or attach a file first");
    let mut displayed = text.to_string();
    for f in files {
        if !displayed.is_empty() {
            displayed.push('\n');
        }
        displayed.push_str(&format!("📎 {}", f.name()));
    }
    ensure!(displayed.len() <= 200 * 1024, "the message is too long");
    Ok(displayed)
}

fn prepare_turn(store: &Path, id: &str, text: &str, files: &[Attachment], correction_only: bool) -> Result<u32> {
    let displayed = displayed_message(text, files)?;
    let text = displayed.as_str();
    let mut chat = load(store, id)?;
    let number = turns(store, id).last().map_or(1, |(number, _)| number + 1);
    let turn = dir(store, id)?.join("turns").join(number.to_string());
    attachment::validate(files, chat.provider)?;
    fs::create_dir_all(&turn)?;
    attachment::save_files(&turn, files)?;
    // Ollama has no session of its own: it gets the conversation so far with every message.
    let prompt = if chat.provider == Provider::Ollama {
        let mut history = String::new();
        for message in messages(store, id).iter().filter(|message| message.role != "error") {
            // A correction that missed the last tool boundary is placed right
            // beside the new message instead, so trimming old history keeps it.
            if message.role == "steer"
                && let Some(n) = message.turn
                && !updates::sent(&dir(store, id)?.join("turns").join(n.to_string())).contains(&message.text)
            {
                continue;
            }
            let who = if message.role == "you" || message.role == "steer" { "Owner" } else { "You (assistant)" };
            history.push_str(&format!("{who}: {}\n\n", message.text));
        }
        if let Some(context) = &chat.context
            && number == 1
        {
            history = format!("{context}\n\n");
        }
        if history.is_empty() { text.to_owned() } else { format!("Conversation so far:\n\n{history}Owner: {text}") }
    } else {
        // A turn that was stopped or failed left no answer, and often no trace in the model's own session (a first
        // turn's session is only kept once it has answered): what the owner asked then goes with the new message.
        let text = match unanswered(&messages(store, id)) {
            Some(earlier) if !correction_only => format!("{earlier}{text}"),
            _ => text.to_owned(),
        };
        match (&chat.context, chat.session.started) {
            (Some(context), false) => format!("{context}\n\n---\n\nThe owner now says:\n\n{text}"),
            _ => text,
        }
    };
    write_atomic(&turn.join("prompt.txt"), prompt.as_bytes())?;
    if !correction_only {
        append(store, id, &Message { role: "you".into(), text: text.into(), time: now(), turn: Some(number) })?;
    }
    if chat.title == "New chat" {
        let line = text.lines().next().unwrap_or(text);
        chat.title = if line.chars().count() > 60 {
            format!("{}…", line.chars().take(59).collect::<String>())
        } else {
            line.to_owned()
        };
    }
    chat.updated = now();
    save(store, &chat)?;
    Ok(number)
}

/// What goes in front of a new message when the turn before it ended without an answer: the owner's messages since
/// the last answer (the newest three, each up to 20,000 characters), why there was no answer, and the rule check.
fn unanswered(conversation: &[Message]) -> Option<String> {
    let since = conversation.iter().rposition(|message| message.role == "model").map_or(0, |at| at + 1);
    let open = &conversation[since..];
    let asked: Vec<&Message> = open.iter().filter(|message| message.role == "you" || message.role == "steer").collect();
    // No note of a stop, a failure or a cut: nothing ended without an answer (a first message, or one being sent).
    let why = open.iter().rev().find(|message| message.role == "error")?;
    if asked.is_empty() {
        return None;
    }
    let why = if why.text.starts_with("Stopped by you") { "the owner stopped it" } else { "it failed or was cut off" };
    let earlier: Vec<String> = asked[asked.len().saturating_sub(3)..]
        .iter()
        .map(|message| message.text.chars().take(20_000).collect::<String>())
        .collect();
    Some(format!(
        "[AssCode] Your last turn in this chat ended without an answer ({why}). You may have no record of it. What the \
         owner had asked then still stands unless the new message says otherwise:\n\n{}\n\n[AssCode] {}\n\n\
         [AssCode] The owner's new message:\n\n",
        earlier.join("\n\n"),
        updates::RULES_FIRST
    ))
}

#[test]
fn a_message_whose_turn_was_stopped_goes_with_the_next_one() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = dir.path();
    for provider in [Provider::Claude, Provider::OpenAi] {
        let chat = create(store, provider, None, None)?;
        let id = &chat.id;
        // 28 Dec 2026: twenty films were asked for, the turn was stopped after 15 s, and the next message was
        // answered by a model that had never heard of them.
        send(store, id, "make me 20 more films")?;
        stopped(store, id)?;
        let turn = send(store, id, "try now i added the folder")?;
        let prompt = fs::read_to_string(dir_of_turn(store, id, turn).join("prompt.txt"))?;
        assert!(prompt.contains("make me 20 more films") && prompt.contains("the owner stopped it"), "{prompt}");
        assert!(prompt.contains(updates::RULES_FIRST) && prompt.ends_with("try now i added the folder"));
        // The owner sees what they typed, not the frame around it.
        assert_eq!(messages(store, id).last().unwrap().text, "try now i added the folder");
        // Once answered, nothing is repeated.
        assert_eq!(work(store, id, turn, |_, _, _, _| Ok("answer".into()))?, 0);
        let turn = send(store, id, "thanks")?;
        assert_eq!(fs::read_to_string(dir_of_turn(store, id, turn).join("prompt.txt"))?, "thanks");
        // A failed turn is no different from a stopped one.
        note(store, id, "Failed: the provider refused")?;
        let turn = send(store, id, "again please")?;
        let prompt = fs::read_to_string(dir_of_turn(store, id, turn).join("prompt.txt"))?;
        assert!(
            prompt.contains("thanks") && prompt.contains("it failed or was cut off") && !prompt.contains("20 more")
        );
    }
    Ok(())
}

#[cfg(test)]
fn dir_of_turn(store: &Path, id: &str, number: u32) -> PathBuf {
    dir(store, id).unwrap().join("turns").join(number.to_string())
}

/// A chat that continues a finished job: same provider, model and tools; the job's request and answer are shown
/// and given to the model with the first message.
pub fn from_task(store: &Path, key: &str) -> Result<Chat> {
    let spec = crate::queue::Queue::open(store, false)?.spec(key)?;
    // The last *attempted* provider may not be the last step in a blocked
    // multi-step job. Never resume its answer with a later step's permissions.
    let attempts = crate::resume::prior_attempts(store, key, None);
    let step = match attempts.last().and_then(|dir| fs::read_to_string(dir.join("step")).ok()) {
        Some(index) => spec.steps.get(index.parse::<usize>()?),
        None => spec.steps.iter().find(|step| matches!(step, crate::queue::Step::Provider { .. })),
    };
    let Some(crate::queue::Step::Provider { provider, model, prompt, policy, .. }) = step.cloned() else {
        bail!("only a model job can be continued as a chat");
    };
    let request = fs::read_to_string(&prompt).unwrap_or_else(|_| "(the job's request file is no longer there)".into());
    let answer = attempts
        .iter()
        .rev()
        .find_map(|attempt| {
            let result: serde_json::Value =
                serde_json::from_slice(&fs::read(attempt.join("result.json")).ok()?).ok()?;
            result["answer"].as_str().map(String::from)
        })
        .context("this job has no answer to continue from")?;
    let cap = |text: &str| -> String { text.chars().take(60_000).collect() };
    let mut chat = create(store, provider, model, policy)?;
    chat.title = format!("Continued: {}", spec.title.chars().take(50).collect::<String>());
    chat.context = Some(format!(
        "This chat continues an earlier AssCode job titled \"{}\".\n\nThe job's request was:\n\n{}\n\nYour answer then was:\n\n{}\n\n{}",
        spec.title,
        cap(&request),
        cap(&answer),
        crate::resume::context(store, key, None)?.text
    ));
    save(store, &chat)?;
    append(store, &chat.id, &Message { role: "you".into(), text: cap(&request), time: now(), turn: None })?;
    append(store, &chat.id, &Message { role: "model".into(), text: cap(&answer), time: now(), turn: None })?;
    Ok(chat)
}

/// The model's answer so far while a turn runs (with tool calls as the stream shows them).
pub fn live(store: &Path, id: &str) -> Option<String> {
    running(store, id)?;
    let (_, turn) = turns(store, id).pop()?;
    fs::read_to_string(turn.join("stream.txt")).ok()
}

fn turn_prompt(store: &Path, chat: &Chat, number: u32, turn: &Path) -> Result<(String, Vec<PathBuf>)> {
    let mut prompt = fs::read_to_string(turn.join("prompt.txt")).context("the message is missing")?;
    let pending: Vec<_> = turns(store, &chat.id)
        .into_iter()
        .filter(|(n, _)| *n < number)
        .flat_map(|(_, dir)| updates::pending(&dir))
        .collect();
    let mut required = String::new();
    if !pending.is_empty() {
        let notes = pending.iter().map(fs::read_to_string).collect::<std::io::Result<Vec<_>>>()?.join("\n");
        required = format!(
            "\n\nUndelivered owner corrections from before this message (the newer request takes precedence):\n{notes}"
        );
    }
    let files = turn.join("attachments.txt");
    if files.try_exists()? {
        required.push_str(&fs::read_to_string(files)?);
    }
    if chat.provider == Provider::Ollama {
        write_atomic(&turn.join(updates::LOCAL_INPUT), required.as_bytes())?;
    } else {
        prompt.push_str(&required);
    }
    Ok((prompt, pending))
}

#[test]
fn a_late_correction_survives_a_failed_turn_until_delivered() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = dir.path();
    for provider in [Provider::Claude, Provider::OpenAi, Provider::Ollama] {
        let chat = create(store, provider, None, None)?;
        let id = &chat.id;
        send(store, id, "Read the logs")?;
        let first = turns(store, id).pop().unwrap().1;
        updates::steer(&first, "Keep original files")?;
        for number in [2, 3] {
            assert_eq!(send(store, id, "Continue")?, number);
            let turn = turns(store, id).pop().unwrap().1;
            let (prompt, pending) = turn_prompt(store, &chat, number, &turn)?;
            let input = fs::read_to_string(turn.join(updates::LOCAL_INPUT)).unwrap_or_default();
            assert!(prompt.contains("Continue") && (prompt + &input).contains("Keep original files"));
            if number == 3 {
                updates::acknowledge(&pending);
            }
        }
        assert!(updates::pending(&first).is_empty());
    }
    Ok(())
}

/// Entry point of a turn worker process: `<exe> --chat-turn STORE ID TURN`. Writes the answer (or why there is
/// none) as the next message. Exit 0 on an answer, 3 when blocked, 4 when it failed.
pub fn turn_worker(store: &Path, id: &str, number: u32) -> i32 {
    // The title never holds up an answer or fails one: it is made beside it and gets a few seconds more at the end.
    // When this process ends, so does the request.
    let (finished, done) = std::sync::mpsc::channel::<()>();
    let (named, naming) = std::sync::mpsc::channel::<()>();
    let (place, chat) = (store.to_path_buf(), id.to_owned());
    std::thread::spawn(move || {
        let _ = title::keep_current(&place, &chat, &done, asscode_providers::name_chat);
        drop(named);
    });
    let code = match work(store, id, number, asscode_providers::run_chat) {
        Ok(code) => code,
        Err(error) => {
            let _ = note(store, id, &format!("Failed: {error:#}"));
            4
        }
    };
    drop(finished);
    let _ = naming.recv_timeout(std::time::Duration::from_secs(15));
    code
}

fn work(
    store: &Path,
    id: &str,
    mut number: u32,
    mut run: impl FnMut(&Job, &Path, &Path, &mut Session) -> std::result::Result<String, Stop>,
) -> Result<i32> {
    let chat_dir = dir(store, id)?;
    let lock = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(chat_dir.join("lock"))?;
    lock.try_lock().context("another turn of this chat is running")?;
    let pid = std::process::id();
    struct Done(PathBuf);
    impl Drop for Done {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let done = Done(chat_dir.join("running"));
    write_atomic(&chat_dir.join("run-start"), number.to_string().as_bytes())?;
    let born = started_at(pid as i32).map_or_else(String::new, |ticks| format!(" {ticks}"));
    write_atomic(&done.0, format!("{pid}{born}").as_bytes())?;
    // Release explicitly while still holding the inbox lock. A concurrent fork can
    // retain the same open file description beyond the worker's last close.
    let finish = |status| -> Result<i32> {
        drop(done);
        lock.unlock()?;
        Ok(status)
    };
    let first = number;
    let mut inflight = None;
    loop {
        let turn = chat_dir.join("turns").join(number.to_string());
        let outcome = (|| -> Result<std::result::Result<String, Stop>> {
            let mut chat = load(store, id)?;
            review::begin(store, &mut chat, &turn, number)?;
            let (prompt, pending) = turn_prompt(store, &chat, number, &turn)?;
            let tools = chat.policy.clone().map(|policy| ToolAccess { policy, store: store.to_path_buf() });
            let job = Job { provider: chat.provider, model: chat.model.clone(), prompt, tools };
            let mut session = chat.session.clone();
            // Should this turn be cut off, its continuation can take up the session the CLI saved so far.
            // (Not for a review turn: a new agent's session is made and checked by the provider.)
            if chat.provider == Provider::Claude
                && !session.started
                && !session.fork
                && !turn.join("review.json").exists()
            {
                if session.id.is_none() {
                    session.id = Some(asscode_providers::new_session_id()?);
                }
                write_atomic(&turn.join(SESSION_BEGUN), session.id.as_deref().unwrap_or_default().as_bytes())?;
            }
            let result = run(&job, &turn, &chat_dir.join("workdir"), &mut session);
            if result.is_ok() {
                updates::acknowledge(&pending);
                if turn.join("review.json").exists() && (!chat.session.started || chat.session.fork) {
                    ensure!(
                        session.started
                            && session.id.is_some()
                            && !chat.agents.iter().any(|a| a.session.id == session.id),
                        "New agent did not get a unique session"
                    );
                }
                chat.session = session;
            } else if turn.join("review.json").exists() {
                return Ok(result);
            }
            chat.updated = now();
            // The chat may have been given a new title during the answer.
            let _guard = inbox_lock(&chat_dir)?;
            let current = load(store, id)?;
            (chat.title, chat.titled) = (current.title, current.titled);
            save(store, &chat)?;
            Ok(result)
        })();
        let (code, message) = match outcome {
            Ok(Ok(answer)) => (0, Message { role: "model".into(), text: answer, time: now(), turn: Some(number) }),
            Ok(Err(Stop::Blocked(reason))) => (
                3,
                Message { role: "error".into(), text: format!("Not sent: {reason}"), time: now(), turn: Some(number) },
            ),
            Ok(Err(Stop::Failed(error))) => (
                4,
                Message { role: "error".into(), text: format!("Failed: {error:#}"), time: now(), turn: Some(number) },
            ),
            Err(error) => (
                4,
                Message { role: "error".into(), text: format!("Failed: {error:#}"), time: now(), turn: Some(number) },
            ),
        };
        let _guard = inbox_lock(&chat_dir)?;
        append(store, id, &message)?;
        if code != 0 {
            return finish(code);
        }
        let _ = fs::remove_file(chat_dir.join(CONTINUED));
        if let Err(error) = crate::evidence::chat_page(store, id) {
            note(store, id, &format!("Evidence could not be archived: {error}"))?;
            return finish(4);
        }
        if let Some(file) = inflight.take() {
            fs::remove_file(file)?;
        }
        let current = load(store, id)?;
        if current.provider == Provider::Ollama && asscode_providers::local::limited(current.model.as_deref()) {
            return finish(0);
        }
        let queued = queued(&chat_dir.join("follow-ups"))?;
        if let Some(file) = queued.into_iter().find(|p| queued_for(p, first, number)) {
            let (text, files) = attachment::load_snapshot(&file)?;
            let sending = file.with_extension("sending");
            fs::rename(file, &sending)?;
            finish::owner_wrote(store, id);
            number = prepare_turn(store, id, &text, &files, false)?;
            inflight = Some(sending);
        } else if !updates::pending(&turn).is_empty() {
            number = prepare_turn(store, id, "Respond to the pending owner corrections below.", &[], true)?;
        } else if let Some(next) = review::next(store, id, &turn, &message.text)? {
            number = next;
        } else if let Some(prompt) = finish::check(store, id, &current)? {
            // The chat says it is finished, but open items it names remain in the project's BACKLOG.md.
            number = prepare_turn(store, id, &prompt, &[], false)?;
        } else {
            return finish(0);
        }
    }
}

/// File changes this chat's tools made that can still be undone.
pub fn undoable(store: &Path, id: &str) -> usize {
    turns(store, id).iter().map(|(_, turn)| asscode_mcp::changes::pending(&turn.join("undo"))).sum()
}

pub fn undo(store: &Path, id: &str) -> Result<asscode_mcp::changes::UndoReport> {
    let dirs: Vec<PathBuf> = turns(store, id).into_iter().map(|(_, turn)| turn).collect();
    asscode_mcp::changes::undo_attempts(&dirs)
}

/// Diffs of this chat's file changes, oldest first.
pub fn diffs(store: &Path, id: &str) -> String {
    let mut text = String::new();
    for (_, turn) in turns(store, id) {
        for change in asscode_mcp::changes::changes(&turn.join("undo")).unwrap_or_default() {
            if !change.undone {
                text.push_str(&change.diff);
                text.push('\n');
            }
        }
    }
    text
}

/// Close nothing on disk: chats stay until deleted. Deleting removes the chat's folder (its CLI session files stay
/// in the CLI's own store).
pub fn delete(store: &Path, id: &str) -> Result<()> {
    ensure!(running(store, id).is_none(), "the model is still answering");
    fs::remove_dir_all(dir(store, id)?)?;
    Ok(())
}

#[test]
fn automatic_chat_followups() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = tmp.path();
    let id = create(store, Provider::Claude, None, None)?.id;
    let first = send(store, &id, "start")?;
    let path = store.join("test.txt");
    fs::write(&path, "snapshot")?;
    let mut calls = 0;
    let mut prompts: Vec<String> = Vec::new();
    let status = work(store, &id, first, |job, turn, _, _| {
        calls += 1;
        prompts.push(job.prompt.clone());
        match calls {
            1 => {
                // Nothing is put into the running answer: each message waits for the answer to finish.
                submit_busy(store, &id, "late correction", &[]).unwrap().unwrap();
                submit_busy(store, &id, "with file", &[Attachment::read(&path).unwrap()]).unwrap().unwrap();
                fs::remove_file(&path).unwrap();
                submit_busy(store, &id, &"x".repeat(2300), &[]).unwrap().unwrap();
                assert!(!job.prompt.contains("late correction"), "a queued message reached the running answer");
            }
            2 | 3 | 4 => {
                if calls == 2 {
                    submit_busy(store, &id, "missed", &[]).unwrap().unwrap();
                }
            }
            5 => {
                updates::acknowledge(&updates::pending(turn));
            }
            _ => panic!("duplicate delivery"),
        }
        Ok("answer".into())
    })?;
    let all = prompts.join("\n---\n");
    assert!(all.contains("late correction") && all.contains("snapshot"), "file message not delivered: {all}");
    assert_eq!(all.matches("late correction").count(), 1, "delivered twice");
    assert!(all.contains("missed"), "message sent during a follow-up was lost");
    assert_eq!(status, 0);
    assert_eq!(queued_count(store, &id)?, 0);
    assert!(submit_busy(store, &id, "idle", &[])?.is_none());
    let next = send(store, &id, "again")?;
    assert_eq!(
        work(store, &id, next, |_, _, _, _| {
            submit_busy(store, &id, &"z".repeat(2100), &[]).unwrap().unwrap();
            Err(Stop::Blocked("limit".into()))
        })?,
        3
    );
    assert_eq!(queued_count(store, &id)?, 1);
    let next = send(store, &id, "new request")?;
    work(store, &id, next, |job, _, _, _| {
        // "again" got no answer (the provider was at its limit): it goes with the next message.
        assert!(job.prompt.ends_with("new request") && job.prompt.contains("\n\nagain\n\n"), "{}", job.prompt);
        Ok("answer".into())
    })?;
    assert_eq!(recover_queued(store, &id)?.0, "z".repeat(2100));
    Ok(())
}

/// A turn whose worker died without a word (logout, crash) is continued by a prepared turn, at most
/// [`MAX_CONTINUES`] times in a row; a turn the owner stopped and markers of older versions are left alone.
#[test]
fn cut_off_turns_continue() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = tmp.path();
    let id = create(store, Provider::Claude, None, None)?.id;
    let path = dir(store, &id)?;
    let first = send(store, &id, "build the thing")?;
    assert!(!interrupted(store, &id) && continue_interrupted(store, &id)?.is_none());
    // A worker that is gone: no process has this pid with this start time.
    let mut gone = std::process::Command::new("/usr/bin/true").spawn()?;
    let pid = gone.id();
    gone.wait()?;
    let cut = |_: &Path| fs::write(path.join("running"), format!("{pid} 1"));

    // Left by 1.0.30 (pid only): not taken as cut off.
    fs::write(path.join("running"), pid.to_string())?;
    assert!(running(store, &id).is_none() && !interrupted(store, &id));
    assert!(interrupted_chats(store).is_empty());

    // This process is alive: a running turn, not a cut-off one.
    let me = std::process::id() as i32;
    fs::write(path.join("running"), format!("{me} {}", started_at(me).unwrap()))?;
    assert_eq!((running(store, &id), interrupted(store, &id)), (Some(me), false));
    // Same pid, another start time: a different process after a new login.
    fs::write(path.join("running"), format!("{me} 1"))?;
    assert!(running(store, &id).is_none() && interrupted(store, &id));

    cut(store)?;
    assert_eq!(interrupted_chats(store), std::slice::from_ref(&id));
    let next = continue_interrupted(store, &id)?.expect("a continuation turn");
    assert_eq!(next, first + 1);
    assert!(!interrupted(store, &id), "the marker is gone, so a second window does not continue it too");
    assert!(continue_interrupted(store, &id)?.is_none());
    let prompt = fs::read_to_string(path.join("turns").join(next.to_string()).join("prompt.txt"))?;
    assert!(prompt.contains("was cut off") && prompt.contains("build the thing"), "{prompt}");
    assert!(prompt.contains(updates::RULES_FIRST), "a continuation checks the rules before it carries on");
    let notes: Vec<String> = messages(store, &id).into_iter().map(|message| message.text).collect();
    assert!(notes.iter().any(|text| text.contains("Continuing by itself (1 of 3)")), "{notes:?}");
    assert_eq!(notes.iter().filter(|text| text.contains("[AssCode, automatic]")).count(), 0, "not shown as yours");

    // Cut off again and again without an answer: three continuations, then it waits for the owner.
    cut(store)?;
    assert!(continue_interrupted(store, &id)?.is_some());
    cut(store)?;
    assert!(continue_interrupted(store, &id)?.is_some());
    cut(store)?;
    assert!(continue_interrupted(store, &id)?.is_none());
    assert!(messages(store, &id).last().unwrap().text.starts_with("Cut off again."));
    assert!(!interrupted(store, &id));

    // An answer starts the count again.
    let turn = send(store, &id, "go on")?;
    assert_eq!(work(store, &id, turn, |_, _, _, _| Ok("answer".into()))?, 0);
    assert!(!path.join("running").exists() && !path.join(CONTINUED).exists());
    cut(store)?;
    assert!(continue_interrupted(store, &id)?.is_some());
    assert!(messages(store, &id).last().unwrap().text.contains("(1 of 3)"));

    // The owner's Stop: nothing looks cut off afterwards.
    cut(store)?;
    stopped(store, &id)?;
    assert!(!interrupted(store, &id) && continue_interrupted(store, &id)?.is_none());
    assert_eq!(messages(store, &id).last().unwrap().text, "Stopped by you.");
    Ok(())
}

/// The real thing: a turn worker (another process) is killed in the middle of its answer, as a logout does. The
/// chat is seen as cut off, continued, and the continuation's answer ends up in the conversation.
#[test]
fn a_killed_worker_is_continued() -> Result<()> {
    if let Some(store) = std::env::var_os("ASSCODE_CUT_OFF_CHILD") {
        let store = PathBuf::from(store);
        let id = fs::read_to_string(store.join("id"))?;
        // An answer that never comes: the parent kills this process while it "works".
        work(&store, &id, 1, |_, turn, _, _| {
            fs::write(turn.join("half-done"), "the model was here")?;
            // Half an answer on screen, one tool call finished and one in flight.
            fs::write(turn.join("stream.txt"), "The build passed and now I am edit")?;
            use asscode_mcp::journal;
            let place = journal::Place { workspace: store.clone(), store: store.clone(), scope: "s".into() };
            journal::open(turn, &place)?;
            let undo = turn.join("undo");
            let built =
                journal::start(turn, "s", &undo, "bash", &serde_json::json!({"command": "python3 release.py"}))?;
            journal::done(turn, &built, true);
            journal::start(turn, "s", &undo, "tell_owner", &serde_json::json!({"message": "the build is done"}))?;
            fs::write(store.join("working"), "")?;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        })?;
        unreachable!();
    }
    let tmp = tempfile::tempdir()?;
    let store = tmp.path();
    let id = create(store, Provider::OpenAi, None, None)?.id;
    fs::write(store.join("id"), &id)?;
    assert_eq!(send(store, &id, "a long job")?, 1);
    let mut worker = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "chat::a_killed_worker_is_continued", "--nocapture"])
        .env("ASSCODE_CUT_OFF_CHILD", store)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !store.join("working").exists() {
        ensure!(std::time::Instant::now() < until && worker.try_wait()?.is_none(), "the worker did not start its turn");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(running(store, &id), Some(worker.id() as i32));
    assert!(!interrupted(store, &id) && continue_interrupted(store, &id)?.is_none(), "a running turn is left alone");
    assert!(send(store, &id, "too early").is_err());

    worker.kill()?;
    worker.wait()?;
    assert!(running(store, &id).is_none() && interrupted(store, &id));
    assert_eq!(messages(store, &id).len(), 1, "the killed worker left no message");
    let next = continue_interrupted(store, &id)?.expect("a continuation");
    assert_eq!(next, 2);
    let mut seen = String::new();
    assert_eq!(
        work(store, &id, next, |job, _, _, _| {
            seen = job.prompt.clone();
            Ok("finished after the cut".into())
        })?,
        0
    );
    assert!(seen.contains("turn 1") && seen.contains("was cut off") && seen.contains("a long job"), "{seen}");
    // The half answer goes back to the model, with what became of its tool calls: one finished (not to be
    // repeated), one in flight whose outcome nobody knows; no result is made up.
    assert!(seen.contains("The build passed and now I am edit") && seen.contains("never run"), "{seen}");
    assert!(seen.contains("bash python3 release.py (ok)"), "{seen}");
    assert!(seen.contains("tell_owner the build is done -> unknown"), "{seen}");
    assert!(dir(store, &id)?.join("turns/1/half-done").exists(), "what the cut turn wrote is still there");
    let all = messages(store, &id);
    let said: Vec<(&str, &str)> = all.iter().map(|message| (message.role.as_str(), message.text.as_str())).collect();
    assert_eq!(said.len(), 4, "{said:?}");
    assert_eq!(said[0], ("you", "a long job"));
    // The owner sees what had been written, and where the cut was.
    assert_eq!(said[1], ("cut", "The build passed and now I am edit\n\n[cut off here: the session ended]"));
    assert!(said[2].1.contains("Continuing by itself (1 of 3)"), "{said:?}");
    assert_eq!(said[3], ("model", "finished after the cut"));
    assert!(!interrupted(store, &id) && running(store, &id).is_none());
    Ok(())
}
