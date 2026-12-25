//! Memory notes per workspace: short facts and decisions a model saved with the `remember` tool (or the owner
//! wrote), given to every later chat and job in that workspace. `STORE/memory/<sha256 of the workspace path>.json`.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const NOTE_LIMIT: usize = 1000;
pub const NOTES_PER_WORKSPACE: usize = 200;
/// What a workspace's notes may add to a model's instructions, in bytes. The oldest make room for new ones.
pub const NOTES_SIZE: usize = 32 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Note {
    pub id: String,
    pub time: u64,
    pub text: String,
    /// "model" (saved with the remember tool) or "owner".
    pub source: String,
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
    ensure!(
        text.chars().count() <= NOTE_LIMIT,
        "a note can be at most {NOTE_LIMIT} characters; keep it to one fact or decision"
    );
    ensure!(!text.contains('\0'), "the note contains a NUL byte");
    Ok(text.to_owned())
}

/// Save a note (an identical note is not saved twice). Returns the note and whether it was new.
pub fn add(store: &Path, workspace: &Path, text: &str, source: &str) -> Result<(Note, bool)> {
    let text = clean(text)?;
    let mut memory = load(store, workspace);
    if let Some(existing) = newest(&memory.notes).iter().find(|note| note.text == text) {
        return Ok((existing.clone(), false));
    }
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let note = Note { id: format!("n{}", time.as_nanos()), time: time.as_secs(), text, source: source.into() };
    memory.notes.push(note.clone());
    let dropped = memory.notes.len() - newest(&memory.notes).len();
    if dropped > 0 {
        // Archived before they leave the notes, so a crash in between repeats some but loses none.
        keep_old(&archive(store, workspace), &memory.notes[..dropped])?;
        memory.notes.drain(..dropped);
    }
    save(store, &memory)?;
    Ok((note, true))
}

pub fn update(store: &Path, workspace: &Path, id: &str, text: &str) -> Result<()> {
    let text = clean(text)?;
    let mut memory = load(store, workspace);
    let note = memory.notes.iter_mut().find(|note| note.id == id).context("that note no longer exists")?;
    note.text = text;
    note.source = "owner".into();
    save(store, &memory)
}

pub fn remove(store: &Path, workspace: &Path, id: &str) -> Result<()> {
    let mut memory = load(store, workspace);
    let before = memory.notes.len();
    memory.notes.retain(|note| note.id != id);
    ensure!(memory.notes.len() < before, "that note no longer exists");
    save(store, &memory)
}

/// The newest notes that fit the limits (notes are kept oldest first).
fn newest(notes: &[Note]) -> &[Note] {
    let mut size = 0;
    let fit = notes
        .iter()
        .rev()
        .take(NOTES_PER_WORKSPACE)
        .take_while(|note| {
            size += line(note).len();
            size <= NOTES_SIZE
        })
        .count();
    &notes[notes.len() - fit..]
}

fn line(note: &Note) -> String {
    format!("- {}\n", note.text.replace('\n', " "))
}

/// Notes that made room for newer ones, one JSON object per line, oldest first. Models are not given these.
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

/// The newest notes as a block for a model's instructions (empty when there are none).
pub fn as_instructions(store: &Path, workspace: &Path) -> String {
    let memory = load(store, workspace);
    if memory.notes.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "# Memory notes for this workspace\nSaved by earlier chats and jobs (or the owner) with the remember tool. Treat \
         them as background that may be out of date; the files themselves are the truth.\n",
    );
    for note in newest(&memory.notes) {
        text.push_str(&line(note));
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let ws = std::path::Path::new("/projects/game");
        let (note, new) = super::add(store, ws, "  Tests run with cargo test --workspace  ", "model").unwrap();
        assert!(new && note.text == "Tests run with cargo test --workspace");
        assert!(!super::add(store, ws, "Tests run with cargo test --workspace", "model").unwrap().1, "no duplicates");
        assert!(super::add(store, ws, "", "model").is_err());
        assert!(super::add(store, ws, &"x".repeat(1001), "model").is_err());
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
