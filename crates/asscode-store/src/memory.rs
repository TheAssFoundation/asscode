//! Memory notes per workspace: short facts and decisions a model saved with the `remember` tool (or the owner
//! wrote), given to every later chat and job in that workspace. `STORE/memory/<sha256 of the workspace path>.json`.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// The longest note a model may save. The longest one ever asked for until 29 December 2026 had 1,183 characters (16
/// of 278 `remember` calls in the tool logs were refused at the old limit of 1,000); the owner's rule: that and half
/// as much again, rounded up to the next hundred.
pub const NOTE_LIMIT: usize = 1800;
pub const NOTES_PER_WORKSPACE: usize = 200;
/// What a workspace's notes may add to a model's instructions, in bytes. The oldest make room for new ones.
pub const NOTES_SIZE: usize = 32 * 1024;
/// The part of [`NOTES_SIZE`] that pinned notes may take, so new notes always have room.
pub const PINNED_SIZE: usize = 16 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Note {
    pub id: String,
    pub time: u64,
    pub text: String,
    /// "model" (saved with the remember tool) or "owner".
    pub source: String,
    /// Never makes room for newer notes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Memory {
    pub workspace: PathBuf,
    pub notes: Vec<Note>,
}

fn file(store: &Path, workspace: &Path) -> PathBuf {
    let digest = format!("{:x}", Sha256::digest(workspace.as_os_str().as_encoded_bytes()));
    store.join("memory").join(format!("{}.json", &digest[..32]))
}

pub fn load(store: &Path, workspace: &Path) -> Memory {
    fs::read(file(store, workspace))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Memory>(&bytes).ok())
        .filter(|memory| memory.workspace == workspace)
        .unwrap_or_else(|| Memory { workspace: workspace.to_path_buf(), notes: vec![] })
}

fn save(store: &Path, memory: &Memory) -> Result<()> {
    let target = file(store, &memory.workspace);
    let dir = target.parent().context("bad memory path")?;
    fs::create_dir_all(dir)?;
    let temporary = target.with_extension(format!("new{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut out = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    out.write_all(&serde_json::to_vec_pretty(memory)?)?;
    out.sync_all()?;
    fs::rename(temporary, target)?;
    Ok(())
}

fn clean(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(!text.is_empty(), "the note is empty");
    let length = text.chars().count();
    ensure!(
        length <= NOTE_LIMIT,
        "this note has {length} characters and a note can be at most {NOTE_LIMIT}; keep it to one fact or decision, or \
         save two notes"
    );
    ensure!(!text.contains('\0'), "the note contains a NUL byte");
    Ok(text.to_owned())
}

/// Save a note (an identical note is not saved twice). Returns the note and whether it was new.
pub fn add(store: &Path, workspace: &Path, text: &str, source: &str) -> Result<(Note, bool)> {
    let text = clean(text)?;
    let mut memory = load(store, workspace);
    if let Some(existing) = kept(&memory.notes).into_iter().find(|note| note.text == text) {
        return Ok((existing.clone(), false));
    }
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let note =
        Note { id: format!("n{}", time.as_nanos()), time: time.as_secs(), text, source: source.into(), pinned: false };
    memory.notes.push(note.clone());
    make_room(store, &mut memory)?;
    save(store, &memory)?;
    Ok((note, true))
}

/// Move the notes that no longer fit to the archive.
fn make_room(store: &Path, memory: &mut Memory) -> Result<()> {
    let stay: HashSet<String> = kept(&memory.notes).into_iter().map(|note| note.id.clone()).collect();
    let (stay, old): (Vec<Note>, Vec<Note>) = memory.notes.drain(..).partition(|note| stay.contains(&note.id));
    if !old.is_empty() {
        // Archived before they leave the notes, so a crash in between repeats some but loses none.
        keep_old(&archive(store, &memory.workspace), &old)?;
    }
    memory.notes = stay;
    Ok(())
}

fn check_pins(notes: &[Note]) -> Result<()> {
    let size: usize = notes.iter().filter(|note| note.pinned).map(|note| line(note).len()).sum();
    ensure!(
        size <= PINNED_SIZE,
        "pinned notes can take {} KiB together, so that new notes still have room; unpin or shorten one first",
        PINNED_SIZE / 1024
    );
    Ok(())
}

/// Pin a note, so it never makes room for newer ones, or unpin it. A note from the archive comes back.
pub fn pin(store: &Path, workspace: &Path, id: &str, pinned: bool) -> Result<()> {
    let mut memory = load(store, workspace);
    if !memory.notes.iter().any(|note| note.id == id) {
        let old = archived(store, workspace).into_iter().find(|note| note.id == id);
        let old = old.context("that note no longer exists")?;
        let at = memory.notes.partition_point(|note| (note.time, &note.id) <= (old.time, &old.id));
        memory.notes.insert(at, old);
    }
    memory.notes.iter_mut().filter(|note| note.id == id).for_each(|note| note.pinned = pinned);
    if pinned {
        check_pins(&memory.notes)?;
    }
    make_room(store, &mut memory)?;
    save(store, &memory)
}

/// What [`supersede`] put in front of a note it retired.
pub const SUPERSEDED: &str = "[superseded by note ";

/// A model's newer note makes older ones obsolete: they leave the notes every chat is given and go to the archive,
/// marked, where a search still finds them with the id of the note that replaced them. Until 1.0.50 a model could
/// only add: a state that changed ten times was ten notes, each given to every chat, the old ones contradicting the
/// new (nine notes on one project's state on 31 December 2026). Only a model's own notes that are not pinned: what
/// the owner wrote, changed or had pinned stays the owner's to retire. Gives, per id, what was done.
pub fn supersede(store: &Path, workspace: &Path, by: &str, ids: &[String]) -> Result<Vec<(String, &'static str)>> {
    let mut memory = load(store, workspace);
    let mut done = Vec::new();
    let mut retired = Vec::new();
    for id in ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty() && *id != by) {
        let Some(at) = memory.notes.iter().position(|note| note.id == id) else {
            done.push((id.to_owned(), "not among the current notes"));
            continue;
        };
        let note = &memory.notes[at];
        if note.pinned {
            done.push((id.to_owned(), "kept: it is pinned (the owner unpins or edits it in the app)"));
        } else if note.source != "model" {
            done.push((id.to_owned(), "kept: the owner wrote or changed it"));
        } else {
            let mut note = memory.notes.remove(at);
            note.text = format!("{SUPERSEDED}{by}] {}", note.text);
            retired.push(note);
            done.push((id.to_owned(), "retired: no longer given to new chats, still found by a search"));
        }
    }
    if !retired.is_empty() {
        // Archived before they leave the notes, so a crash in between repeats some but loses none.
        keep_old(&archive(store, workspace), &retired)?;
        save(store, &memory)?;
    }
    Ok(done)
}

/// Notes that made room and are not in use now, newest first.
pub fn archived(store: &Path, workspace: &Path) -> Vec<Note> {
    let text = fs::read_to_string(archive(store, workspace)).unwrap_or_default();
    let mut seen: HashSet<String> = load(store, workspace).notes.into_iter().map(|note| note.id).collect();
    let old: Vec<Note> = text.lines().rev().filter_map(|line| serde_json::from_str(line).ok()).collect();
    old.into_iter().filter(|note: &Note| seen.insert(note.id.clone())).collect()
}

pub fn update(store: &Path, workspace: &Path, id: &str, text: &str) -> Result<()> {
    let text = clean(text)?;
    let mut memory = load(store, workspace);
    let note = memory.notes.iter_mut().find(|note| note.id == id).context("that note no longer exists")?;
    note.text = text;
    note.source = "owner".into();
    check_pins(&memory.notes)?;
    save(store, &memory)
}

pub fn remove(store: &Path, workspace: &Path, id: &str) -> Result<()> {
    let mut memory = load(store, workspace);
    let before = memory.notes.len();
    memory.notes.retain(|note| note.id != id);
    ensure!(memory.notes.len() < before, "that note no longer exists");
    // A note that once came back from the archive still has its old copy there; a search must not find it again.
    forget_old(&archive(store, workspace), id)?;
    save(store, &memory)
}

fn forget_old(path: &Path, id: &str) -> Result<()> {
    let Ok(text) = fs::read_to_string(path) else { return Ok(()) };
    let is_it = |line: &&str| serde_json::from_str::<Note>(line).is_ok_and(|note| note.id == id);
    if !text.lines().any(|line| is_it(&line)) {
        return Ok(());
    }
    let left: String = text.lines().filter(|line| !is_it(line)).map(|line| format!("{line}\n")).collect();
    let temporary = path.with_extension(format!("new{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut out = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    out.write_all(left.as_bytes())?;
    out.sync_all()?;
    fs::rename(temporary, path)?;
    Ok(())
}

/// A note found by [`search`].
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub note: Note,
    /// Not among the notes models are given by themselves.
    pub older: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The best ones, newest first among equals, at most the limit asked for.
    pub hits: Vec<Hit>,
    pub total: usize,
    /// False when no note has every word; `hits` are then those with the most of them.
    pub every_word: bool,
}

/// The places whose notes concern a chat: its workspace, and every place that is one of its folders, lies inside one
/// or is around one. Notes are filed under the place a chat had when it saved them, so a chat opened on a list of
/// folders would otherwise miss what was learned while the folder around them was open. The workspace of such a chat
/// (the folders' common parent) does not count as a folder: what lies elsewhere inside it is not the chat's.
pub fn places(store: &Path, workspace: &Path, folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = vec![workspace.to_path_buf()];
    let files = fs::read_dir(store.join("memory")).into_iter().flatten().flatten().map(|entry| entry.path());
    for file in files.filter(|path| path.extension().is_some_and(|end| end == "json")) {
        let Some(place) = fs::read(file).ok().and_then(|bytes| serde_json::from_slice::<Memory>(&bytes).ok()) else {
            continue;
        };
        let place = place.workspace;
        if !found.contains(&place) && folders.iter().any(|own| own.starts_with(&place) || place.starts_with(own)) {
            found.push(place);
        }
    }
    found
}

/// Search the notes of these workspaces, those in the archive too. Upper and lower case are the same, and words may
/// be parts of longer ones.
pub fn search(store: &Path, workspaces: &[PathBuf], query: &str, limit: usize) -> Result<Found> {
    let query = query.to_lowercase();
    let words: HashSet<&str> = query.split_whitespace().collect();
    ensure!(!words.is_empty(), "give at least one word to search for");
    ensure!(words.len() <= 20, "search for at most 20 words");
    let mut texts = HashSet::new();
    let mut hits: Vec<(usize, Hit)> = Vec::new();
    for workspace in workspaces {
        let notes = load(store, workspace).notes;
        let given: HashSet<String> = kept(&notes).into_iter().map(|note| note.id.clone()).collect();
        for note in notes.into_iter().rev().chain(archived(store, workspace)) {
            let text = note.text.to_lowercase();
            let count = words.iter().filter(|word| text.contains(**word)).count();
            if count > 0 && texts.insert(note.text.clone()) {
                hits.push((count, Hit { older: !given.contains(&note.id), note }));
            }
        }
    }
    let best = hits.iter().map(|(count, _)| *count).max().unwrap_or(0);
    hits.retain(|(count, _)| *count == best);
    hits.sort_by_key(|(_, hit)| std::cmp::Reverse(hit.note.time));
    let total = hits.len();
    let hits = hits.into_iter().take(limit).map(|(_, hit)| hit).collect();
    Ok(Found { hits, total, every_word: best == words.len() })
}

/// Every pinned note and the newest others that fit the limits, in the order they are kept (oldest first).
fn kept(notes: &[Note]) -> Vec<&Note> {
    let pinned = || notes.iter().filter(|note| note.pinned);
    let mut size: usize = pinned().map(|note| line(note).len()).sum();
    let room = NOTES_PER_WORKSPACE.saturating_sub(pinned().count());
    let newest: HashSet<&str> = notes
        .iter()
        .rev()
        .filter(|note| !note.pinned)
        .take(room)
        .take_while(|note| {
            size += line(note).len();
            size <= NOTES_SIZE
        })
        .map(|note| note.id.as_str())
        .collect();
    notes.iter().filter(|note| note.pinned || newest.contains(note.id.as_str())).collect()
}

/// A note as models get it. `clean` keeps notes short; one that got into the file another way is cut here.
fn line(note: &Note) -> String {
    let text = note.text.replace('\n', " ");
    match text.char_indices().nth(NOTE_LIMIT) {
        Some((end, _)) => format!("- {} [cut: this note is longer than {NOTE_LIMIT} characters]\n", &text[..end]),
        None => format!("- {text}\n"),
    }
}

/// Notes that made room for newer ones, one JSON object per line, oldest first. Models find these only by
/// searching.
fn archive(store: &Path, workspace: &Path) -> PathBuf {
    file(store, workspace).with_extension("archive.jsonl")
}

fn keep_old(path: &Path, notes: &[Note]) -> Result<()> {
    let mut text = String::new();
    for note in notes {
        text.push_str(&serde_json::to_string(note)?);
        text.push('\n');
    }
    let mut out = OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    Ok(())
}

/// Every workspace with notes.
pub fn workspaces(store: &Path) -> Vec<Memory> {
    let mut all: Vec<Memory> = fs::read_dir(store.join("memory"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| serde_json::from_slice::<Memory>(&fs::read(entry.path()).ok()?).ok())
        .filter(|memory| !memory.notes.is_empty())
        .collect();
    all.sort_by(|a, b| a.workspace.cmp(&b.workspace));
    all
}

/// The pinned and the newest notes as a block for a model's instructions (empty when there are none).
pub fn as_instructions(store: &Path, workspace: &Path) -> String {
    let memory = load(store, workspace);
    if memory.notes.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "# Memory notes for this workspace\nSaved by earlier chats and jobs (or the owner) with the remember tool. Treat \
         them as background that may be out of date; the files themselves are the truth. When you find one that is no \
         longer true, or save a newer state of the same thing, retire the old one with remember's replaces.\n",
    );
    let given = kept(&memory.notes);
    let older = memory.notes.len() - given.len() + archived(store, workspace).len();
    if older > 0 {
        text.push_str(&format!(
            "{older} older notes are not listed here; search them with the recall tool before you work out something \
             that may already be known.\n"
        ));
    }
    for note in given {
        text.push_str(&line(note));
    }
    text
}

#[cfg(test)]
mod tests {
    /// AC-57: a newer note retires the older ones it replaces, but never the owner's or a pinned one.
    #[test]
    fn a_newer_note_retires_the_models_older_ones_and_leaves_the_owners() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ws) = (dir.path(), std::path::Path::new("/projects/game"));
        let (old, _) = super::add(store, ws, "State: the run is paused", "model").unwrap();
        let (rule, _) = super::add(store, ws, "RULE: never push untested work", "model").unwrap();
        let (owner, _) = super::add(store, ws, "the owner's own words", "owner").unwrap();
        super::pin(store, ws, &rule.id, true).unwrap();
        let (new, _) = super::add(store, ws, "State: the run was started at noon", "model").unwrap();
        let ids = [old.id.clone(), rule.id.clone(), owner.id.clone(), "n1".to_owned(), new.id.clone()];
        let done = super::supersede(store, ws, &new.id, &ids).unwrap();
        let said: Vec<&str> = done.iter().map(|(_, what)| &what[..what.find([':', ' ']).unwrap()]).collect();
        assert_eq!(said, ["retired", "kept", "kept", "not"], "{done:?}");
        let given = super::as_instructions(store, ws);
        assert!(!given.contains("the run is paused") && given.contains("started at noon"), "{given}");
        assert!(given.contains("never push untested work") && given.contains("the owner's own words"));
        assert!(given.contains("1 older notes are not listed here"), "{given}");
        let found = super::search(store, &[ws.to_path_buf()], "paused", 5).unwrap();
        assert_eq!(found.hits.len(), 1);
        assert!(
            found.hits[0].older
                && found.hits[0].note.text.starts_with(&format!("{}{}] State", super::SUPERSEDED, new.id))
        );
        // Twice is once.
        assert_eq!(
            super::supersede(store, ws, &new.id, std::slice::from_ref(&old.id)).unwrap()[0].1,
            "not among the current notes"
        );
        assert_eq!(super::archived(store, ws).len(), 1);
    }

    #[test]
    fn a_pinned_note_survives_eviction_and_an_archived_one_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let ws = std::path::Path::new("/projects/game");
        let (rule, _) = super::add(store, ws, "RULE: the owner decides releases", "model").unwrap();
        let (plain, _) = super::add(store, ws, "plain old note", "model").unwrap();
        super::pin(store, ws, &rule.id, true).unwrap();
        for index in 0..100 {
            super::add(store, ws, &format!("{index} {}", "x".repeat(900)), "model").unwrap();
        }
        let given = super::as_instructions(store, ws);
        assert!(given.contains("- RULE: the owner decides releases\n") && given.contains("- 99 "));
        assert!(!given.contains("plain old note") && given.len() < 34 * 1024);
        assert_eq!(super::load(store, ws).notes[0].id, rule.id, "still on disk, in its place");
        // The other one is in the archive and can be brought back, pinned.
        assert!(super::archived(store, ws).iter().any(|note| note.id == plain.id));
        super::pin(store, ws, &plain.id, true).unwrap();
        assert!(super::as_instructions(store, ws).contains("- plain old note\n"));
        assert!(!super::archived(store, ws).iter().any(|note| note.id == plain.id));
        // Unpinned, it is an old note again and makes room; pinning it once more finds one copy.
        super::pin(store, ws, &plain.id, false).unwrap();
        for text in ["a", "b"] {
            super::add(store, ws, &text.repeat(1000), "model").unwrap();
        }
        assert!(!super::as_instructions(store, ws).contains("plain old note"));
        assert_eq!(super::archived(store, ws).iter().filter(|note| note.id == plain.id).count(), 1);
        // Pins cannot take all the room.
        let ids: Vec<String> = super::load(store, ws).notes.into_iter().map(|note| note.id).collect();
        let refused = ids.iter().filter_map(|id| super::pin(store, ws, id, true).err()).count();
        assert!(refused > 0);
        let (_, new) = super::add(store, ws, &"n".repeat(1000), "model").unwrap();
        assert!(new && super::as_instructions(store, ws).contains(&"n".repeat(1000)));
    }

    #[test]
    fn a_search_finds_archived_notes_and_never_deleted_ones() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let (ws, other) = (std::path::PathBuf::from("/projects/game"), std::path::PathBuf::from("/projects/other"));
        let (old, _) = super::add(store, &ws, "Shader cache: clear it with tools/Wipe.sh", "model").unwrap();
        super::add(store, &other, "Shader secrets of another project", "model").unwrap();
        assert!(!super::as_instructions(store, &ws).contains("recall"), "nothing older to search");
        for index in 0..60 {
            super::add(store, &ws, &format!("{index} {}", "x".repeat(900)), "model").unwrap();
        }
        let given = super::as_instructions(store, &ws);
        assert!(!given.contains("Shader cache") && given.contains("older notes are not listed here"));
        let find = |query: &str| super::search(store, std::slice::from_ref(&ws), query, 5).unwrap();
        let found = find("WIPE shader");
        assert!(found.every_word && found.total == 1 && found.hits[0].older && found.hits[0].note.id == old.id);
        let some = find("shader unicorn");
        assert!(!some.every_word && some.hits[0].note.id == old.id, "the closest ones when none has every word");
        assert_eq!(find("unicorn").total, 0);
        let many = find("xxx");
        assert!(many.total == 60 && many.hits.len() == 5 && !many.hits[0].older);
        assert!(super::search(store, std::slice::from_ref(&ws), "  ", 5).is_err());
        assert_eq!(super::search(store, &[ws.clone(), other], "shader", 5).unwrap().total, 2, "only places asked for");
        // Brought back from the archive and then deleted by the owner: gone for good, and nothing else with it.
        let before = super::archived(store, &ws).len();
        super::pin(store, &ws, &old.id, true).unwrap();
        assert!(!find("wipe").hits[0].older);
        super::remove(store, &ws, &old.id).unwrap();
        assert_eq!(find("wipe").total, 0);
        assert!(super::archived(store, &ws).len() >= before - 1);
    }

    #[test]
    fn a_chat_with_several_folders_reaches_the_notes_around_and_inside_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let path = std::path::PathBuf::from;
        for place in ["/", "/home/me", "/home/me/docs/game", "/home/me/private", "/srv/other"] {
            super::add(store, &path(place), &format!("note of {place}"), "model").unwrap();
        }
        // Folders in different places: their common parent is "/", which must not open every note there is.
        let mut found = super::places(store, &path("/"), &[path("/home/me/docs"), path("/var/log")]);
        found.sort();
        assert_eq!(found, [path("/"), path("/home/me"), path("/home/me/docs/game")]);
        assert_eq!(super::places(store, &path("/new"), &[path("/new")]), [path("/new"), path("/")]);
    }

    #[test]
    fn the_longest_note_ever_asked_for_fits_with_half_as_much_again() {
        let dir = tempfile::tempdir().unwrap();
        let ws = std::path::Path::new("/projects/game");
        let (note, new) = super::add(dir.path(), ws, &"x".repeat(super::NOTE_LIMIT), "model").unwrap();
        assert!(new && note.text.len() == super::NOTE_LIMIT);
        assert!(
            super::as_instructions(dir.path(), ws).contains(&"x".repeat(super::NOTE_LIMIT)),
            "given whole, not cut"
        );
    }

    #[test]
    fn notes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let ws = std::path::Path::new("/projects/game");
        let (note, new) = super::add(store, ws, "  Tests run with cargo test --workspace  ", "model").unwrap();
        assert!(new && note.text == "Tests run with cargo test --workspace");
        assert!(!super::add(store, ws, "Tests run with cargo test --workspace", "model").unwrap().1, "no duplicates");
        assert!(super::add(store, ws, "", "model").is_err());
        let refusal = super::add(store, ws, &"x".repeat(super::NOTE_LIMIT + 1), "model").unwrap_err().to_string();
        assert!(refusal.contains("this note has 1801 characters") && refusal.contains("at most 1800"), "{refusal}");
        assert!(super::load(store, std::path::Path::new("/projects/other")).notes.is_empty(), "per workspace");
        super::update(store, ws, &note.id, "Tests: cargo test").unwrap();
        assert!(super::as_instructions(store, ws).contains("- Tests: cargo test"));
        assert_eq!(super::workspaces(store).len(), 1);
        super::remove(store, ws, &note.id).unwrap();
        assert!(super::as_instructions(store, ws).is_empty());
    }

    #[test]
    fn the_oldest_notes_make_room_for_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let ws = std::path::Path::new("/projects/game");
        // Notes saved before there was a limit: all still on disk, only the newest given to models.
        let notes = (0..150)
            .map(|index| super::Note {
                id: format!("n{index}"),
                time: index,
                text: format!("note-{index}. {}", "é".repeat(400)),
                source: "model".into(),
                pinned: false,
            })
            .collect::<Vec<_>>();
        super::save(store, &super::Memory { workspace: ws.into(), notes: notes.clone() }).unwrap();
        let given = super::as_instructions(store, ws);
        assert!(given.len() <= 33 * 1024, "{}", given.len());
        assert!(given.contains("- note-149. ") && !given.contains("- note-0. "));
        assert_eq!(super::load(store, ws).notes.len(), 150, "reading changes nothing");
        // An old note that no model sees any more can be saved again; it comes back as the newest.
        let (_, new) = super::add(store, ws, &notes[0].text, "model").unwrap();
        assert!(new);
        let kept = super::load(store, ws).notes;
        assert!(kept.len() < 150 && kept.last().unwrap().text == notes[0].text);
        assert_eq!(kept[kept.len() - 2], notes[149], "order kept, newest stay");
        // Nothing is lost: what made room is in the archive, oldest first.
        let archive = std::fs::read_to_string(super::archive(store, ws)).unwrap();
        let old: Vec<super::Note> = archive.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(old.len() + kept.len(), 151);
        assert_eq!(old[..], notes[..old.len()]);
        assert_eq!(super::workspaces(store).len(), 1, "the archive is not a workspace");
        // Many tiny notes never fill up either.
        for index in 0..250 {
            super::add(store, ws, &format!("tiny {index}"), "model").unwrap();
        }
        let kept = super::load(store, ws).notes;
        assert!(kept.len() <= super::NOTES_PER_WORKSPACE && kept.last().unwrap().text == "tiny 249");
    }
}
