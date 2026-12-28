//! The call journal: what a model asked for and whether it finished, so that work cut off by a logout or a crash is
//! not redone blindly.
//!
//! Every tool call writes "start" before it acts and "done" after (`calls.jsonl` next to the tool log). A call with a
//! start and no done was in flight when the cut came. What happens to it depends on its class:
//! - repeatable (twice equals once: reads, builds, tests, whole-file writes): run it again;
//! - check (AssCode can see whether it landed: edits, commits, background starts, questions): looked up in
//!   [`recover`], never redone blindly;
//! - once (effects AssCode cannot see: unknown commands, requests to outside services, messages to the owner): the
//!   model is told the outcome is unknown.
//!
//! No result is ever invented: the report says what the files, the repository and the stores show, and nothing else.
use crate::changes;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

pub const FILE: &str = "calls.jsonl";
/// Environment variable a shell command gets: an id for this action that is the same when the action is repeated
/// after a cut, and new for a deliberate second call. Meant as the idempotency key of requests to outside services.
pub const ACTION_ENV: &str = "ASSCODE_ACTION_ID";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Repeatable,
    Check,
    Once,
}

/// One call, folded from its journal lines.
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub id: String,
    pub tool: String,
    /// The arguments with long strings shortened (the journal is not a second copy of file contents).
    pub args: Value,
    /// SHA-256 of the complete arguments.
    pub args_sha: String,
    pub class: Class,
    /// Why it is in that class, in a few words.
    pub why: String,
    pub action: String,
    /// The newest undo checkpoint when the call started: later ones are this call's (or a later call's).
    pub undo_seq: u32,
    pub time: u64,
    /// A sandboxed command had finished and its file changes were being copied back.
    pub applying: bool,
    /// "ok" or "error" once the call returned.
    pub done: Option<String>,
    /// What [`recover`] found for a call that was in flight.
    pub landing: Option<Landing>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landing {
    /// "landed", "not_landed", "partly" or "unknown".
    pub state: String,
    pub detail: String,
}

impl Landing {
    fn new(state: &str, detail: impl Into<String>) -> Self {
        Self { state: state.into(), detail: detail.into() }
    }
}

/// Where the folders and stores of a journal's run are (its first line).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Place {
    pub workspace: PathBuf,
    pub store: PathBuf,
    pub scope: String,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// Append one line. A line torn by an earlier crash (no newline at the end of the file) is closed first, so it
/// cannot swallow this one.
pub fn append_line(path: &Path, line: &str, sync: bool) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let mut text = String::with_capacity(line.len() + 2);
    if file.seek(SeekFrom::End(0))? > 0 {
        let mut last = [0u8; 1];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            text.push('\n');
        }
    }
    text.push_str(line);
    text.push('\n');
    file.write_all(text.as_bytes())?;
    if sync {
        file.sync_data()?;
    }
    Ok(())
}

fn shorten(value: &Value) -> Value {
    match value {
        Value::String(text) if text.chars().count() > 300 => {
            json!(format!("{}… [{} characters]", text.chars().take(300).collect::<String>(), text.chars().count()))
        }
        Value::Array(items) => Value::Array(items.iter().take(40).map(shorten).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, value)| (key.clone(), shorten(value))).collect()),
        other => other.clone(),
    }
}

/// SHA-256 of a call's arguments (object keys in sorted order, as serde_json keeps them).
pub fn args_sha(args: &Value) -> String {
    changes::sha(serde_json::to_string(args).unwrap_or_default().as_bytes())
}

/// The first word of each command in a shell line, roughly: split at `;`, `&&`, `||`, `|` and newlines, skip variable
/// assignments. Quotes are not understood, which only ever makes the answer more careful.
fn segments(command: &str) -> Vec<Vec<String>> {
    // "2>&1" and its relatives join output streams; their "&" does not separate commands.
    let command = ["2>&1", "1>&2", ">&2", "&>"].iter().fold(command.to_owned(), |text, join| text.replace(join, " "));
    command
        .split(['\n', ';', '|', '&'])
        .map(|part| {
            part.split_whitespace()
                .skip_while(|word| word.contains('=') && !word.starts_with('-') && !word.starts_with('='))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|words| !words.is_empty())
        .collect()
}

fn makes_commit(command: &str) -> bool {
    segments(command).iter().any(|words| words[0] == "git" && words.iter().any(|word| word == "commit"))
}

/// Whether running a shell line twice leaves the same state as running it once: every command in it is a known
/// build, test, read or whole-file write. Anything not known counts as not repeatable.
fn shell_repeatable(command: &str) -> bool {
    if command.contains(">>") {
        return false;
    }
    segments(command).iter().all(|words| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let rest = &words[1..];
        let has =
            |flags: &[&str]| rest.iter().any(|word| flags.iter().any(|flag| word == flag || word.starts_with(flag)));
        match words[0] {
            "cd" | "ls" | "cat" | "head" | "tail" | "grep" | "rg" | "find" | "wc" | "sort" | "uniq" | "cut"
            | "echo" | "printf" | "test" | "[" | "true" | "false" | "pwd" | "which" | "file" | "stat" | "du" | "df"
            | "diff" | "cmp" | "sha256sum" | "b2sum" | "md5sum" | "date" | "env" | "tr" | "basename" | "dirname"
            | "readlink" | "realpath" | "exit" | "set" | "export" | "sleep" | "nproc" | "uname" | "id" | "jq"
            | "column" => {
                // find can delete and run programs
                !(words[0] == "find" && has(&["-delete", "-exec", "-ok"]))
            }
            "sed" => !has(&["-i", "--in-place"]),
            "awk" => true,
            "make" | "ninja" | "cmake" | "meson" | "gcc" | "cc" | "g++" | "c++" | "clang" | "clang++" | "rustc"
            | "pytest" | "ctest" | "tsc" | "rustfmt" | "clippy-driver" => true,
            "cargo" => matches!(
                rest.iter().find(|word| !word.starts_with('-') && !word.starts_with('+')).copied(),
                Some("build" | "check" | "test" | "clippy" | "fmt" | "doc" | "metadata" | "tree" | "bench" | "fetch")
            ),
            "go" => matches!(rest.first().copied(), Some("build" | "test" | "vet" | "fmt")),
            "npm" | "pnpm" | "yarn" => {
                matches!(rest.first().copied(), Some("test" | "ci"))
                    || rest.starts_with(&["run", "build"])
                    || rest.starts_with(&["run", "test"])
            }
            "python" | "python3" => rest.starts_with(&["-m", "pytest"]) || rest.starts_with(&["-m", "unittest"]),
            // Deleting what is already gone, and making what is already there, change nothing.
            "rm" | "touch" | "cp" => true,
            "mkdir" => has(&["-p"]),
            "git" => matches!(
                rest.iter().find(|word| !word.starts_with('-')).copied(),
                Some(
                    "status"
                        | "diff"
                        | "log"
                        | "show"
                        | "rev-parse"
                        | "ls-files"
                        | "add"
                        | "fetch"
                        | "push"
                        | "describe"
                )
            ),
            // A plain download asks and changes nothing; anything that sends data is a request with an effect.
            "curl" => !has(&["-X", "--request", "-d", "--data", "-F", "--form", "-T", "--upload-file", "--json"]),
            "wget" => !has(&["--post", "--method", "--body"]),
            _ => false,
        }
    })
}

/// The class of a call and why.
pub fn classify(tool: &str, args: &Value) -> (Class, &'static str) {
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    match tool {
        "read_file" | "list_dir" | "search_files" | "find_files" | "lsp" | "view_image" | "list_commands"
        | "shared_context" | "recall" => (Class::Repeatable, "a read"),
        "web_search" | "web_fetch" => (Class::Repeatable, "a request that only reads"),
        "job_status" => (Class::Repeatable, "a read; a plan is replaced as a whole"),
        "recipe" => (Class::Repeatable, "a read, or a recipe saved as a whole under its name"),
        "remember" => (Class::Repeatable, "an identical note is not saved twice"),
        "write_file" => (Class::Repeatable, "the whole file is written"),
        "edit_file" | "patch_files" if text("action") == "preview" => (Class::Repeatable, "a preview"),
        "patch_files" if text("action") == "commit" => (Class::Check, "it creates a commit"),
        "edit_file" | "patch_files" => (Class::Check, "an edit applied twice can change the file twice"),
        "bash_job" if text("action") == "stop" => (Class::Repeatable, "stopping what has stopped changes nothing"),
        "bash_job" => (Class::Repeatable, "a status read; a job's changes are applied once"),
        "ask_owner" => (Class::Check, "the owner would be asked twice"),
        "tell_owner" => (Class::Once, "the owner would be told twice"),
        "open_path" => (Class::Once, "a window would open twice"),
        "run_command" => (Class::Once, "a registered command; what it does is not known to AssCode"),
        "bash" => {
            let command = text("command");
            if makes_commit(command) {
                (Class::Check, "it creates a commit")
            } else if flag("background") {
                (Class::Check, "it starts a background job")
            } else if shell_repeatable(command) {
                (Class::Repeatable, "builds, tests, reads and whole-file writes only")
            } else {
                (Class::Once, "a command AssCode cannot tell to be repeatable")
            }
        }
        _ => (Class::Once, "a tool AssCode does not know"),
    }
}

/// The journals that belong to the same chat or the same task as `dir` (its own included).
fn related(dir: &Path) -> Vec<PathBuf> {
    let Some(parent) = dir.parent() else { return vec![dir.to_path_buf()] };
    let chat = parent.file_name().is_some_and(|name| name == "turns");
    let task = fs::read(dir.join("task")).ok();
    let mut found: Vec<PathBuf> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|other| other == dir || chat || (task.is_some() && fs::read(other.join("task")).ok() == task))
        .filter(|other| other.join(FILE).is_file() || other == dir)
        .collect();
    found.sort();
    found
}

/// The id of an action: the same for a call repeated after a cut, different for a deliberate second call. It counts
/// how often this exact call has already finished in this chat or task.
pub fn action_id(dir: &Path, scope: &str, tool: &str, sha: &str) -> String {
    let finished = related(dir)
        .iter()
        .flat_map(|dir| entries(dir))
        .filter(|entry| entry.tool == tool && entry.args_sha == sha && entry.done.as_deref() == Some("ok"))
        .count();
    let digest = changes::sha(format!("asscode-action\n{scope}\n{tool}\n{sha}\n{finished}").as_bytes());
    format!("a{}", &digest[..32])
}

/// Write the journal's first line (once per run folder).
pub fn open(dir: &Path, place: &Place) -> Result<()> {
    let path = dir.join(FILE);
    if fs::metadata(&path).map_or(true, |meta| meta.len() == 0) {
        append_line(&path, &json!({"state": "open", "place": place, "time": now()}).to_string(), true)?;
    }
    Ok(())
}

/// Record that a call starts. Returns its journal id. The line is on disk before the call acts.
pub fn start(dir: &Path, scope: &str, undo: &Path, tool: &str, args: &Value) -> Result<String> {
    let (class, why) = classify(tool, args);
    let sha = args_sha(args);
    let mut random = [0u8; 6];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let id = format!("c{}", random.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    let undo_seq = changes::list(undo).ok().and_then(|all| all.iter().map(|c| c.seq).max()).unwrap_or(0);
    let line = json!({
        "id": id, "state": "start", "time": now(), "tool": tool, "args": shorten(args), "args_sha": sha,
        "class": class, "why": why, "action": action_id(dir, scope, tool, &sha), "undo_seq": undo_seq,
    });
    append_line(&dir.join(FILE), &line.to_string(), class != Class::Repeatable)
        .context("cannot write the call journal")?;
    Ok(id)
}

/// A sandboxed command has ended and its file changes are about to be copied into the folders.
pub fn applying(dir: &Path, id: &str) {
    let _ = append_line(&dir.join(FILE), &json!({"id": id, "state": "applying"}).to_string(), true);
}

/// Record that a call returned.
pub fn done(dir: &Path, id: &str, ok: bool) {
    let line = json!({"id": id, "state": "done", "verdict": if ok { "ok" } else { "error" }, "time": now()});
    let _ = append_line(&dir.join(FILE), &line.to_string(), true);
}

/// Where a journal's run worked.
pub fn place(dir: &Path) -> Option<Place> {
    let text = fs::read_to_string(dir.join(FILE)).ok()?;
    text.lines().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        (value["state"] == "open").then(|| serde_json::from_value(value["place"].clone()).ok())?
    })
}

/// Every call of a run, oldest first. Lines that do not parse (a line torn by the cut) are skipped: a start that
/// never reached the disk is a call that never acted.
pub fn entries(dir: &Path) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(dir.join(FILE)) else { return Vec::new() };
    let mut order = Vec::new();
    let mut found: BTreeMap<String, Entry> = BTreeMap::new();
    for value in text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let Some(id) = value["id"].as_str() else { continue };
        match value["state"].as_str() {
            Some("start") => {
                let Ok(class) = serde_json::from_value::<Class>(value["class"].clone()) else { continue };
                order.push(id.to_owned());
                found.insert(
                    id.to_owned(),
                    Entry {
                        id: id.to_owned(),
                        tool: value["tool"].as_str().unwrap_or_default().to_owned(),
                        args: value["args"].clone(),
                        args_sha: value["args_sha"].as_str().unwrap_or_default().to_owned(),
                        class,
                        why: value["why"].as_str().unwrap_or_default().to_owned(),
                        action: value["action"].as_str().unwrap_or_default().to_owned(),
                        undo_seq: value["undo_seq"].as_u64().unwrap_or(0) as u32,
                        time: value["time"].as_u64().unwrap_or(0),
                        applying: false,
                        done: None,
                        landing: None,
                    },
                );
            }
            Some("applying") => {
                if let Some(entry) = found.get_mut(id) {
                    entry.applying = true;
                }
            }
            Some("done") => {
                if let Some(entry) = found.get_mut(id) {
                    entry.done = Some(value["verdict"].as_str().unwrap_or("ok").to_owned());
                }
            }
            Some("resolved") => {
                if let Some(entry) = found.get_mut(id) {
                    entry.landing = serde_json::from_value(value["landing"].clone()).ok();
                }
            }
            _ => {}
        }
    }
    order.into_iter().filter_map(|id| found.remove(&id)).collect()
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("/usr/bin/git")
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The text after `-m` in a shell line (the first one), without its quotes; None when there is none or it is built
/// from variables.
fn commit_message(command: &str) -> Option<String> {
    let at = command.find(" -m ").map(|at| at + 4).or_else(|| command.find(" -m\"").map(|at| at + 3))?;
    let rest = command[at..].trim_start();
    let quote = rest.chars().next()?;
    let message = if quote == '"' || quote == '\'' {
        let end = rest[1..].find(quote)?;
        &rest[1..1 + end]
    } else {
        rest.split_whitespace().next()?
    };
    (!message.is_empty() && !message.contains('$') && !message.contains('`')).then(|| message.to_owned())
}

/// Folders a shell line may have worked in: the workspace and every `cd DIR` or `-C DIR` in it.
fn work_dirs(workspace: &Path, command: &str) -> Vec<PathBuf> {
    let mut dirs = vec![workspace.to_path_buf()];
    let words: Vec<&str> = command.split_whitespace().collect();
    for pair in words.windows(2) {
        if pair[0] == "cd" || pair[0] == "-C" {
            let name = pair[1].trim_matches(|c| c == '"' || c == '\'' || c == ';' || c == '&');
            let name = name.strip_prefix("~/").map_or_else(
                || PathBuf::from(name),
                |rest| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            );
            let dir = if name.is_absolute() { name } else { dirs.last().unwrap().join(name) };
            if dir.is_dir() {
                dirs.push(dir);
            }
        }
    }
    dirs.reverse();
    dirs.dedup();
    dirs
}

/// Did the commit of a cut-off `git commit` land? It did when the newest commit carries the expected message; the
/// working tree should then be clean.
fn commit_landing(workspace: &Path, command: &str) -> Landing {
    let Some(message) = commit_message(command) else {
        return Landing::new(
            "unknown",
            "the commit message could not be read from the command: compare `git log -1` and `git status` with what you \
             meant to commit before committing again",
        );
    };
    let subject = message.lines().next().unwrap_or_default().trim().to_owned();
    let mut seen = Vec::new();
    for dir in work_dirs(workspace, command) {
        let Some(top) = git(&dir, &["rev-parse", "--show-toplevel"]) else { continue };
        if seen.contains(&top) {
            continue;
        }
        let last = git(&dir, &["log", "-1", "--format=%h %s"]).unwrap_or_default();
        let last = last.trim();
        if last.split_once(' ').is_some_and(|(_, found)| found == subject) {
            let dirty =
                git(&dir, &["status", "--porcelain", "--untracked-files=no"]).is_some_and(|out| !out.trim().is_empty());
            return Landing::new(
                "landed",
                format!(
                    "the newest commit in {} is \"{last}\"{}: do not commit again",
                    top.trim(),
                    if dirty {
                        "; tracked files have changes that are not in it"
                    } else {
                        " and the tracked files are clean"
                    }
                ),
            );
        }
        seen.push(top);
    }
    let locks: Vec<String> = work_dirs(workspace, command)
        .iter()
        .filter_map(|dir| git(dir, &["rev-parse", "--absolute-git-dir"]))
        .map(|dir| format!("{}/index.lock", dir.trim()))
        .filter(|lock| Path::new(lock).exists())
        .collect();
    let lock = match locks.first() {
        Some(lock) => format!(
            ". The cut-off git left its lock file {lock}: remove it if no other git is running there, then commit again"
        ),
        None => String::new(),
    };
    Landing::new(
        "not_landed",
        format!(
            "no repository the command worked in has \"{subject}\" as its newest commit: the commit was not made{lock}"
        ),
    )
}

/// What the checkpoints say about an edit that was in flight.
fn edit_landing(entry: &Entry, place: &Place, undo: &Path) -> Landing {
    let made: Vec<changes::Checkpoint> =
        changes::list(undo).unwrap_or_default().into_iter().filter(|c| c.seq > entry.undo_seq).collect();
    let sha_now = |path: &str| fs::read(place.workspace.join(path)).ok().map(|bytes| changes::sha(&bytes));
    // An edit killed between staging and renaming leaves its temporary file: that write did not happen.
    let mut folders: Vec<PathBuf> =
        made.iter().filter_map(|c| place.workspace.join(&c.path).parent().map(Path::to_path_buf)).collect();
    for path in entry.args.get("path").and_then(Value::as_str).into_iter().chain(
        entry
            .args
            .get("edits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|edit| edit["path"].as_str()),
    ) {
        if let Some(parent) = place.workspace.join(path).parent() {
            folders.push(parent.to_path_buf());
        }
    }
    folders.sort();
    folders.dedup();
    let mut leftovers = 0;
    for folder in folders {
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if file.file_name().to_str().is_some_and(|name| name.starts_with(".asscode-write-"))
                && file.metadata().is_ok_and(|meta| meta.is_file())
                && fs::remove_file(file.path()).is_ok()
            {
                leftovers += 1;
            }
        }
    }
    let note =
        if leftovers > 0 { format!(" ({leftovers} unfinished temporary file(s) removed)") } else { String::new() };
    if made.is_empty() {
        return Landing::new("not_landed", format!("no file was changed{note}: make the edit again"));
    }
    let (mut landed, mut missing, mut other) = (Vec::new(), Vec::new(), Vec::new());
    for checkpoint in &made {
        let current = sha_now(&checkpoint.path);
        let before = checkpoint.existed.then(|| checkpoint.before_sha.clone());
        if (!checkpoint.deleted && current.as_deref() == Some(checkpoint.after_sha.as_str()))
            || (checkpoint.deleted && current.is_none())
        {
            landed.push(checkpoint.path.clone());
        } else if current == before {
            // The checkpoint was saved, the file never replaced: without this mark Undo would refuse the whole chat.
            let _ = fs::write(undo.join(format!("{}.undone", checkpoint.seq)), []);
            missing.push(checkpoint.path.clone());
        } else {
            other.push(checkpoint.path.clone());
        }
    }
    match (landed.is_empty(), missing.is_empty(), other.is_empty()) {
        (false, true, true) => {
            Landing::new("landed", format!("{} has the edit: do not make it again", landed.join(", ")))
        }
        (true, false, true) => {
            Landing::new("not_landed", format!("{} is unchanged{note}: make the edit again", missing.join(", ")))
        }
        (_, _, true) => Landing::new(
            "partly",
            format!(
                "edited: {}; not edited: {}{note}. Make only the missing edits",
                landed.join(", "),
                missing.join(", ")
            ),
        ),
        _ => Landing::new(
            "unknown",
            format!(
                "{} changed in a way that matches neither before nor after the edit: read it before editing",
                other.join(", ")
            ),
        ),
    }
}

fn landing(entry: &Entry, place: &Place, dir: &Path) -> Landing {
    let undo = crate::undo_dir(&dir.join("tools.jsonl"));
    let command = entry.args.get("command").and_then(Value::as_str).unwrap_or_default();
    let flag = |key: &str| entry.args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let sandboxed = entry.tool == "bash" && !flag("desktop") && !flag("background");
    match (entry.tool.as_str(), entry.class) {
        ("patch_files", _) if entry.args.get("action").and_then(Value::as_str) == Some("commit") => {
            // The same look-up as for a shell commit: the newest commit of the repository the first path is in.
            let first = entry.args["paths"].get(0).and_then(Value::as_str).unwrap_or_default();
            let subject = entry.args.get("message").and_then(Value::as_str).unwrap_or_default();
            let subject = subject.lines().next().unwrap_or_default().replace(['"', '$', '`'], "");
            let mut folder = place.workspace.join(first);
            if !folder.is_dir() {
                folder.pop();
            }
            commit_landing(&place.workspace, &format!("cd {} && git commit -m \"{subject}\"", folder.display()))
        }
        ("edit_file" | "patch_files", _) => edit_landing(entry, place, &undo),
        ("ask_owner", _) => {
            let asked = questions_of(&entry.args);
            let open: Vec<_> = asscode_store::questions::pending(&place.store)
                .into_iter()
                .filter(|question| {
                    question.origin == dir
                        && asked.iter().any(|asked| {
                            question.question.starts_with(asked.split("… [").next().unwrap_or(asked).trim())
                        })
                })
                .collect();
            let mut answers = Vec::new();
            for question in &open {
                if let Some(answer) =
                    asscode_store::questions::withdraw(&place.store, &question.id).filter(|a| !a.skipped)
                {
                    let said = format!("{} {}", answer.chosen.join("; "), answer.text.trim()).trim().to_owned();
                    answers.push(if asked.len() > 1 { format!("{} → {said}", question.question) } else { said });
                }
            }
            match answers.join(" | ") {
                said if !said.is_empty() => {
                    Landing::new("landed", format!("the owner answered: {said}. Do not ask again"))
                }
                _ => Landing::new(
                    "not_landed",
                    "the question was taken back unanswered: ask again if you still need the answer",
                ),
            }
        }
        ("bash", Class::Check) if makes_commit(command) && !sandboxed => commit_landing(&place.workspace, command),
        ("bash", Class::Check) if flag("background") => {
            let jobs = crate::background::jobs_dir(&place.store);
            let found = fs::read_dir(jobs).into_iter().flatten().flatten().find_map(|job| {
                let spec: crate::background::Spec =
                    serde_json::from_slice(&fs::read(job.path().join("spec.json")).ok()?).ok()?;
                (spec.command.ends_with(command) && spec.started + 5 >= entry.time).then_some(spec.id)
            });
            match found {
                Some(id) => Landing::new(
                    "landed",
                    format!("the background job was started as {id}: check it with bash_job, do not start it again"),
                ),
                None => Landing::new("not_landed", "no background job was started: start it again"),
            }
        }
        ("bash", _) if sandboxed => {
            let arrived: Vec<String> = changes::list(&undo)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.seq > entry.undo_seq)
                .map(|c| c.path)
                .collect();
            if !entry.applying {
                Landing::new(
                    if entry.class == Class::Once { "unknown" } else { "not_landed" },
                    "the command ran in the sandbox and was cut before its file changes were copied back: nothing changed in \
                     your folders. What it did outside the sandbox (over the network), if anything, is not known",
                )
            } else if arrived.is_empty() {
                Landing::new(
                    "unknown",
                    "the command had ended and its file changes were about to be copied back; none arrived",
                )
            } else {
                Landing::new(
                    "partly",
                    format!(
                        "the command had ended; while its file changes were copied back the cut came. Arrived: {}. Others may be \
                         missing: its output was lost with the sandbox",
                        arrived.join(", ")
                    ),
                )
            }
        }
        _ => Landing::new(
            "unknown",
            "AssCode cannot see whether it took effect. Look for its effect first. If you cannot tell and doing it twice \
             could do harm, ask the owner with ask_owner instead of repeating it",
        ),
    }
}

/// Processes that still carry this action id in their environment (a shell command of a cut-off run and what it
/// started), after waiting up to `patience` for them to end.
fn wait_gone(action: &str, patience: std::time::Duration) -> Vec<i32> {
    if action.is_empty() {
        return Vec::new();
    }
    let needle = format!("{ACTION_ENV}={action}");
    let running = || -> Vec<i32> {
        fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
            .filter(|pid| {
                fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|environ| environ.split(|byte| *byte == 0).any(|variable| variable == needle.as_bytes()))
                    && fs::read_to_string(format!("/proc/{pid}/stat"))
                        .is_ok_and(|stat| stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
            })
            .collect()
    };
    let asked = std::time::Instant::now();
    loop {
        let alive = running();
        if alive.is_empty() || asked.elapsed() >= patience {
            return alive;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Look up every call that was in flight when the run was cut: did it land? Cleans up what the cut left half done
/// (temporary files, checkpoints of writes that never happened, questions nobody waits for) and writes the finding
/// into the journal, so asking again gives the same answer. Only for a run whose processes are gone.
pub fn recover(dir: &Path) -> Vec<Entry> {
    let Some(place) = place(dir) else { return entries(dir) };
    let mut all = entries(dir);
    for entry in &mut all {
        // Repeatable calls are simply run again; only a sandbox command cut while its files were copied back is
        // looked at, to say which files arrived.
        if entry.done.is_some() || entry.landing.is_some() || (entry.class == Class::Repeatable && !entry.applying) {
            continue;
        }
        // A command of the cut-off run can outlive it for a moment (it is asked to end when its caller dies): what
        // it did is only looked at once it is gone.
        let alive = if entry.tool == "bash" {
            wait_gone(&entry.action, std::time::Duration::from_secs(15))
        } else {
            Vec::new()
        };
        let found = if alive.is_empty() {
            landing(entry, &place, dir)
        } else {
            Landing::new(
                "unknown",
                format!(
                    "the command is still running (process {}): wait for it or ask the owner; do not start it again",
                    alive.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
                ),
            )
        };
        let _ = append_line(
            &dir.join(FILE),
            &json!({"id": entry.id, "state": "resolved", "landing": found}).to_string(),
            true,
        );
        entry.landing = Some(found);
    }
    all
}

/// The questions of an `ask_owner` call: one, or the several asked together.
fn questions_of(args: &Value) -> Vec<&str> {
    let several = args["questions"].as_array().into_iter().flatten().filter_map(|each| each["question"].as_str());
    args["question"].as_str().into_iter().chain(several).collect()
}

fn shown(entry: &Entry) -> String {
    let args = &entry.args;
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let what = match entry.tool.as_str() {
        "bash" => text("command").to_owned(),
        "run_command" => text("name").to_owned(),
        "ask_owner" => questions_of(args).join(" / "),
        "tell_owner" => text("message").to_owned(),
        "patch_files" => args
            .get("edits")
            .and_then(Value::as_array)
            .map(|edits| edits.iter().filter_map(|edit| edit["path"].as_str()).collect::<Vec<_>>().join(", "))
            .unwrap_or_default(),
        _ => text("path").to_owned(),
    };
    let what: String = what.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
    format!("{} {what}", entry.tool).trim().to_owned()
}

/// What the model is told about the tool calls of a cut-off run. Empty when the run made no calls.
pub fn report(dir: &Path) -> String {
    let all = recover(dir);
    if all.is_empty() {
        return String::new();
    }
    let (open, finished): (Vec<&Entry>, Vec<&Entry>) = all.iter().partition(|entry| entry.done.is_none());
    let mut text = String::from("Tool calls of the cut-off turn, from AssCode's journal (nothing here is guessed):\n");
    let effects: Vec<&&Entry> = finished.iter().filter(|entry| entry.class != Class::Repeatable).collect();
    text.push_str(&format!(
        "- {} call(s) had finished before the cut; their effects are in place. Do not repeat these:\n",
        finished.len()
    ));
    for entry in effects.iter().rev().take(30).rev() {
        text.push_str(&format!("  - {} ({})\n", shown(entry), entry.done.as_deref().unwrap_or("ok")));
    }
    if effects.is_empty() {
        text.push_str("  - (all of them were reads, builds, tests or whole-file writes)\n");
    }
    if open.is_empty() {
        text.push_str("- No tool call was in flight when the cut came.\n");
    } else {
        text.push_str("- In flight when the cut came (you got no result, and none is made up here):\n");
        for entry in &open {
            let line = match (&entry.landing, entry.class) {
                (Some(landing), _) => format!("{}: {}", landing.state.replace('_', " "), landing.detail),
                (None, _) => format!("repeatable ({}): run it again", entry.why),
            };
            text.push_str(&format!("  - {} -> {line}\n", shown(entry)));
        }
    }
    text.push_str(&format!(
        "- A shell command gets ${ACTION_ENV}: it is the same value when you repeat a cut-off command. Send it as the \
         idempotency key when a command makes a request to an outside service, so a repeated request counts once.\n"
    ));
    text
}

/// [`report`], but only for a run that left a call in flight (a job attempt that ended in order needs none).
pub fn cut_report(dir: &Path) -> String {
    if entries(dir).iter().any(|entry| entry.done.is_none()) { report(dir) } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(command: &str) -> Value {
        json!({"command": command})
    }

    #[test]
    fn classes() {
        for (command, class) in [
            ("cargo build --release 2>&1 | tail -3", Class::Repeatable),
            ("cd app && make -j4 && ./build/app > out.txt", Class::Once),
            ("cd app && make -j4", Class::Repeatable),
            ("echo line >> notes.txt", Class::Once),
            ("git add -A && git commit -m \"Add notes\"", Class::Check),
            ("git push origin main", Class::Repeatable),
            ("curl -s https://example.org/page", Class::Repeatable),
            ("curl -s -X POST https://example.org/charge", Class::Once),
            ("rm -rf build && mkdir -p build", Class::Repeatable),
            ("python3 deploy.py", Class::Once),
            ("sed -i s/a/b/ file", Class::Once),
            ("find . -name '*.o' -delete", Class::Once),
            ("echo \"a; ./send\"", Class::Once),
        ] {
            assert_eq!(classify("bash", &bash(command)).0, class, "{command}");
        }
        assert_eq!(classify("bash", &json!({"command": "make", "background": true})).0, Class::Check);
        assert_eq!(classify("write_file", &json!({"path": "a"})).0, Class::Repeatable);
        assert_eq!(classify("edit_file", &json!({"path": "a"})).0, Class::Check);
        assert_eq!(classify("tell_owner", &json!({})).0, Class::Once);
        assert_eq!(classify("something_new", &json!({})).0, Class::Once);
    }

    #[test]
    fn a_torn_line_does_not_swallow_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let undo = dir.path().join("undo");
        let first = start(dir.path(), "s", &undo, "tell_owner", &json!({"message": "one"})).unwrap();
        // The cut came in the middle of the next line.
        let mut file = OpenOptions::new().append(true).open(dir.path().join(FILE)).unwrap();
        file.write_all(br#"{"id":"c1","state":"sta"#).unwrap();
        drop(file);
        let second = start(dir.path(), "s", &undo, "tell_owner", &json!({"message": "two"})).unwrap();
        done(dir.path(), &second, true);
        let all = entries(dir.path());
        assert_eq!(all.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), [first.as_str(), second.as_str()]);
        assert_eq!((all[0].done.as_deref(), all[1].done.as_deref()), (None, Some("ok")));
    }

    #[test]
    fn the_action_id_survives_a_cut_and_changes_for_a_second_call() {
        let root = tempfile::tempdir().unwrap();
        let turns = root.path().join("turns");
        let (one, two) = (turns.join("1"), turns.join("2"));
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        let args = bash("curl -X POST http://service/charge");
        let sha = args_sha(&args);
        let cut = start(&one, "chat", &one.join("undo"), "bash", &args).unwrap();
        let before = entries(&one)[0].action.clone();
        // The continuation (another turn) repeats the call that was cut: same id.
        assert_eq!(action_id(&two, "chat", "bash", &sha), before);
        let again = start(&two, "chat", &two.join("undo"), "bash", &args).unwrap();
        assert_eq!(entries(&two)[0].action, before);
        done(&two, &again, true);
        // Once it has finished, the same call made again is a new action.
        assert_ne!(action_id(&two, "chat", "bash", &sha), before);
        // Another chat never shares ids.
        assert_ne!(action_id(&one, "other", "bash", &sha), before);
        let _ = cut;
    }

    /// An edit cut at each of its three stages: nothing written yet, checkpoint saved but file not replaced, done.
    #[test]
    fn an_edit_in_flight_is_looked_up_not_redone() {
        let root = tempfile::tempdir().unwrap();
        let (ws, dir) = (root.path().join("ws"), root.path().join("run"));
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let undo = dir.join("undo");
        open(&dir, &Place { workspace: ws.clone(), store: root.path().join("store"), scope: "s".into() }).unwrap();
        let edit = |name: &str| json!({"path": name, "old_text": "alpha", "new_text": "alpha\nbeta"});
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(ws.join(name), "alpha\n").unwrap();
        }
        // a.txt: cut while the new contents were staged in a temporary file.
        start(&dir, "s", &undo, "edit_file", &edit("a.txt")).unwrap();
        fs::write(ws.join(".asscode-write-XyZ"), "alpha\nbeta\n").unwrap();
        let found = recover(&dir);
        assert_eq!(found[0].landing.as_ref().unwrap().state, "not_landed");
        assert!(!ws.join(".asscode-write-XyZ").exists(), "the leftover is removed");
        // b.txt: the checkpoint was saved, the file never replaced.
        start(&dir, "s", &undo, "edit_file", &edit("b.txt")).unwrap();
        let seq = changes::record(&undo, Path::new("b.txt"), Some((b"alpha\n", 0o644)), b"alpha\nbeta\n").unwrap();
        let found = recover(&dir);
        assert_eq!(found[1].landing.as_ref().unwrap().state, "not_landed");
        assert!(undo.join(format!("{seq}.undone")).exists(), "Undo will not trip over a write that never happened");
        // c.txt: replaced, only the result never reached the model.
        start(&dir, "s", &undo, "edit_file", &edit("c.txt")).unwrap();
        changes::record(&undo, Path::new("c.txt"), Some((b"alpha\n", 0o644)), b"alpha\nbeta\n").unwrap();
        fs::write(ws.join("c.txt"), "alpha\nbeta\n").unwrap();
        let found = recover(&dir);
        assert_eq!(found[2].landing.as_ref().unwrap().state, "landed");
        // Asking again changes nothing: the findings are in the journal.
        assert_eq!(
            recover(&dir).iter().map(|entry| entry.landing.clone().unwrap().state).collect::<Vec<_>>(),
            ["not_landed", "not_landed", "landed"]
        );
        let text = report(&dir);
        assert!(text.contains("edit_file c.txt -> landed") && text.contains("edit_file a.txt -> not landed"), "{text}");
    }

    /// A commit in flight: landed when the newest commit carries the message, otherwise not.
    #[test]
    fn decisions_in_flight_are_taken_back_together() {
        use asscode_store::questions::{self, Ask, Choice};
        let root = tempfile::tempdir().unwrap();
        let (dir, store) = (root.path().join("run"), root.path().join("store"));
        fs::create_dir_all(&dir).unwrap();
        let place = Place { workspace: root.path().into(), store: store.clone(), scope: "s".into() };
        let args = json!({"questions": [{"question": "Saving?", "options": [{"label": "A"}, {"label": "B"}]},
            {"question": "Menu?", "options": [{"label": "A"}, {"label": "B"}]}]});
        let option = |label: &str| Choice { label: label.into(), description: String::new() };
        let one = |question: &str| Ask {
            question: question.into(),
            options: vec![option("A"), option("B")],
            multiple: false,
        };
        questions::ask_all(&store, vec![one("Saving?"), one("Menu?")], &dir).unwrap();
        let other = questions::ask(&store, "Of another chat?", vec![option("A"), option("B")], false, root.path());
        open(&dir, &place).unwrap();
        start(&dir, "s", &dir.join("undo"), "ask_owner", &args).unwrap();
        let cut = entries(&dir).remove(0);
        assert_eq!(shown(&cut), "ask_owner Saving? / Menu?");
        assert_eq!(landing(&cut, &place, &dir).state, "not_landed");
        let left = questions::pending(&store);
        assert_eq!(left.iter().map(|q| &q.id).collect::<Vec<_>>(), [&other.unwrap()], "only this call's questions");
    }

    #[test]
    fn asscodes_own_notes_are_not_a_programs_error() {
        let own = format!("exit status 1\n--- stdout ---\n\n--- stderr ---\n\n{}\n", crate::DESKTOP_NOTE);
        assert_eq!(asscode_store::failures::error_line(crate::programs_part(&own).unwrap()), None);
        let sandboxed = "exit status 2\n--- stdout ---\n\n--- stderr ---\nls: cannot access 'x': No such file\n\n--- \
                         workspace changes ---\nnone\n(3 path(s) masked by the owner's hidden list)\n";
        let line = asscode_store::failures::error_line(crate::programs_part(sandboxed).unwrap());
        assert_eq!(line.as_deref(), Some("ls: cannot access 'x': No such file"));
        assert_eq!(crate::programs_part("waiting for approval #3"), None);
    }

    #[test]
    fn a_commit_in_flight_is_looked_up() {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        let run = |args: &[&str]| {
            assert!(
                Command::new("/usr/bin/git")
                    .args(args)
                    .current_dir(&ws)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "{args:?}"
            );
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "test@example.invalid"]);
        run(&["config", "user.name", "Test"]);
        fs::write(ws.join("notes.txt"), "alpha\n").unwrap();
        run(&["add", "notes.txt"]);
        run(&["commit", "-q", "-m", "Start"]);
        let command = "git add notes.txt && git commit -q -m \"Add beta (task T1)\"";
        assert_eq!(commit_landing(&ws, command).state, "not_landed");
        fs::write(ws.join("notes.txt"), "alpha\nbeta\n").unwrap();
        run(&["add", "notes.txt"]);
        assert_eq!(commit_landing(&ws, command).state, "not_landed", "staged is not committed");
        run(&["commit", "-q", "-m", "Add beta (task T1)"]);
        let landed = commit_landing(&ws, command);
        assert_eq!(landed.state, "landed");
        assert!(landed.detail.contains("tracked files are clean"), "{}", landed.detail);
    }

    #[test]
    fn commit_messages() {
        assert_eq!(
            commit_message("git add -A && git commit -q -m \"Add beta (T1)\" && git log").as_deref(),
            Some("Add beta (T1)")
        );
        assert_eq!(commit_message("git commit -m 'one two'").as_deref(), Some("one two"));
        assert_eq!(commit_message("git commit -m \"$MESSAGE\""), None);
        assert_eq!(commit_message("git commit -F message.txt"), None);
    }
}
