//! Checkpoints, diffs and undo for files written by the model.
//!
//! Before `write_file` touches anything it records a checkpoint in the job's `undo/` folder: the old bytes (or
//! that the file did not exist) and the new bytes. If the checkpoint cannot be written, the write is refused, so
//! every change can be shown and undone. Undo works newest first and only restores a file that still holds exactly
//! what the model wrote: if anything changed it since, the whole undo stops before touching any file.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DIFF_LIMIT: usize = 200 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Checkpoint {
    pub seq: u32,
    /// Workspace-relative path.
    pub path: String,
    pub existed: bool,
    pub before_sha: String,
    pub after_sha: String,
    pub time: u64,
    /// Permission bits of the file before the write (restored by undo).
    #[serde(default = "default_mode")]
    pub mode: u32,
    /// The change deleted the file (undo puts it back).
    #[serde(default)]
    pub deleted: bool,
    /// Folders AssCode created for this file (outermost first); undo removes them again when they are empty.
    #[serde(default)]
    pub created_dirs: Vec<String>,
}

fn default_mode() -> u32 {
    0o644
}

#[derive(Clone, Debug, Serialize)]
pub struct Change {
    pub checkpoint: Checkpoint,
    pub undone: bool,
    /// Unified diff (old -> new) as the model wrote it.
    pub diff: String,
}

pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("bad checkpoint path")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    Ok(())
}

/// Record a checkpoint before a write. `before` is None when the file does not exist yet.
pub fn record(undo: &Path, relative: &Path, before: Option<(&[u8], u32)>, after: &[u8]) -> Result<u32> {
    record_change(undo, relative, before, Some(after), &[])
}

/// Like `record`, for a new file whose folders AssCode created (outermost first).
pub fn record_in_new_folders(undo: &Path, relative: &Path, after: &[u8], created_dirs: &[String]) -> Result<u32> {
    record_change(undo, relative, None, Some(after), created_dirs)
}

/// Record a checkpoint before deleting a file.
pub fn record_delete(undo: &Path, relative: &Path, before: (&[u8], u32)) -> Result<u32> {
    record_change(undo, relative, Some(before), None, &[])
}

fn record_change(
    undo: &Path,
    relative: &Path,
    before: Option<(&[u8], u32)>,
    after: Option<&[u8]>,
    created_dirs: &[String],
) -> Result<u32> {
    let deleted = after.is_none();
    let after = after.unwrap_or_default();
    let (before, mode) = match before {
        Some((bytes, mode)) => (Some(bytes), mode),
        None => (None, default_mode()),
    };
    fs::create_dir_all(undo)?;
    fs::set_permissions(undo, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    let guard = fs::File::open(undo)?;
    guard.lock()?;
    let seq = list(undo)?.iter().map(|c| c.seq + 1).max().unwrap_or(1);
    let checkpoint = Checkpoint {
        seq,
        path: relative.to_str().context("path is not UTF-8")?.to_owned(),
        existed: before.is_some(),
        before_sha: sha(before.unwrap_or_default()),
        after_sha: sha(after),
        time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs()),
        mode,
        deleted,
        created_dirs: created_dirs.to_vec(),
    };
    // Publish the metadata last. On a failed save remove only the pieces we
    // created, so partial data cannot block later writes or break rollback.
    let mut saved = Vec::new();
    let result = (|| -> Result<()> {
        for (ext, data) in [("before", before), ("after", (!deleted).then_some(after))] {
            if let Some(bytes) = data {
                let path = undo.join(format!("{seq}.{ext}"));
                write_new(&path, bytes)?;
                saved.push(path);
            }
        }
        write_new(&undo.join(format!("{seq}.json")), &serde_json::to_vec(&checkpoint)?)
    })();
    if let Err(error) = result {
        for path in saved {
            fs::remove_file(path).context("could not clean up incomplete checkpoint")?;
        }
        return Err(error);
    }
    Ok(seq)
}

pub fn list(undo: &Path) -> Result<Vec<Checkpoint>> {
    let mut checkpoints = Vec::new();
    let Ok(entries) = fs::read_dir(undo) else { return Ok(checkpoints) };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            checkpoints.push(serde_json::from_slice(&fs::read(&path)?).context("damaged checkpoint")?);
        }
    }
    checkpoints.sort_by_key(|checkpoint: &Checkpoint| checkpoint.seq);
    Ok(checkpoints)
}

/// A unified diff of two texts (for showing a proposed change).
pub fn unified_text(path: &str, before: &str, after: &str) -> String {
    unified(path, before, after)
}

fn unified(path: &str, before: &str, after: &str) -> String {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut text = diff.unified_diff().context_radius(3).header(&format!("a/{path}"), &format!("b/{path}")).to_string();
    if text.len() > DIFF_LIMIT {
        let cut = (0..=DIFF_LIMIT).rev().find(|index| text.is_char_boundary(*index)).unwrap_or(0);
        text.truncate(cut);
        text.push_str("\n[diff truncated]\n");
    }
    text
}

/// How many changes can still be undone, from the file names alone: windows ask this several times a second, and the
/// saved copies of a long chat can be more than a gigabyte.
pub fn pending(undo: &Path) -> usize {
    let (mut made, mut undone) = (0, 0);
    for entry in fs::read_dir(undo).into_iter().flatten().flatten() {
        match entry.path().extension().and_then(|ext| ext.to_str()) {
            Some("json") => made += 1,
            Some("undone") => undone += 1,
            _ => {}
        }
    }
    usize::saturating_sub(made, undone)
}

/// A saved copy for showing its diff: None for a binary file, known by a NUL near its start (as git does) without
/// reading the rest.
fn text(path: &Path) -> Option<String> {
    let Ok(mut file) = fs::File::open(path) else { return Some(String::new()) };
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(8192).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    file.read_to_end(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

/// Every checkpoint of a job with its diff.
pub fn changes(undo: &Path) -> Result<Vec<Change>> {
    list(undo)?
        .into_iter()
        .map(|checkpoint| {
            let seq = checkpoint.seq;
            let before = text(&undo.join(format!("{seq}.before")));
            let diff = match before.and_then(|before| Some((before, text(&undo.join(format!("{seq}.after")))?))) {
                Some((before, after)) => unified(&checkpoint.path, &before, &after),
                None => format!("binary change to {}\n", checkpoint.path),
            };
            let undone = undo.join(format!("{seq}.undone")).exists();
            Ok(Change { checkpoint, undone, diff })
        })
        .collect()
}

/// When the folder of saved copies last changed; every new checkpoint and every undo changes it.
pub fn stamp(undo: &Path) -> Option<SystemTime> {
    fs::metadata(undo).and_then(|meta| meta.modified()).ok()
}

/// `changes` for a window that asks again and again: read once, and again only after something changed.
#[derive(Default)]
pub struct Seen(std::collections::HashMap<PathBuf, (Option<SystemTime>, Vec<Change>)>);

impl Seen {
    pub fn changes(&mut self, undo: &Path) -> &[Change] {
        let now = stamp(undo);
        if self.0.get(undo).is_none_or(|(then, _)| *then != now) {
            self.0.insert(undo.to_owned(), (now, changes(undo).unwrap_or_default()));
        }
        &self.0[undo].1
    }

    /// Forget everything but these folders.
    pub fn keep(&mut self, folders: &[PathBuf]) {
        self.0.retain(|folder, _| folders.contains(folder));
    }
}

#[derive(Debug, Default, Serialize)]
pub struct UndoReport {
    pub restored: Vec<String>,
    pub removed: Vec<String>,
}

/// A task's attempt folders (STORE/attempts/N with a `task` file naming it), oldest first.
pub fn task_attempts(store: &Path, key: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<(u64, PathBuf)> = fs::read_dir(store.join("attempts"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| fs::read_to_string(dir.join("task")).is_ok_and(|task| task == key))
        .filter_map(|dir| Some((dir.file_name()?.to_str()?.parse().ok()?, dir)))
        .collect();
    dirs.sort();
    dirs.into_iter().map(|(_, dir)| dir).collect()
}

/// A decision closes the entire chain of attempts that used that checkout.
/// Later revisions may have their own, still-open worktree.
pub fn undo_scope(attempts: &[PathBuf]) -> &[PathBuf] {
    let start = attempts.iter().rposition(|dir| dir.join("decision").is_file()).map_or(0, |i| i + 1);
    &attempts[start..]
}

/// Undo every remaining file change of a task, newest attempt first. The workspace comes from the policy the
/// task's tools used (its mcp-job.json), never from the caller.
pub fn undo_task(store: &Path, key: &str) -> Result<UndoReport> {
    undo_attempts(undo_scope(&task_attempts(store, key))).map_err(|error| {
        if error.to_string() == NOTHING_LEFT {
            anyhow::anyhow!("this task has no file changes left to undo")
        } else {
            error
        }
    })
}

const NOTHING_LEFT: &str = "no file changes left to undo";

/// Undo the remaining file changes of these run folders (oldest first in the list), newest first.
pub fn undo_attempts(attempts: &[PathBuf]) -> Result<UndoReport> {
    let mut total = UndoReport::default();
    let mut batches = Vec::new();
    let mut expected = std::collections::HashMap::new();
    for attempt in attempts.iter().rev() {
        let undo = crate::undo_dir(&attempt.join("tools.jsonl"));
        let pending = selected(&undo, |_| true)?;
        if pending.is_empty() {
            continue;
        }
        let job: crate::JobConfig = serde_json::from_slice(&fs::read(attempt.join("mcp-job.json"))?)
            .context("this task's tool settings are missing")?;
        let (profile, _) = asscode_policy::profile::Profile::load(&job.policy)?;
        validate_undo(&undo, &profile.workspace, &pending, &mut expected)?;
        batches.push((undo, profile.workspace, pending));
    }
    // Check the entire revision chain before touching even the newest file.
    for (undo, workspace, pending) in batches {
        let report = restore(&undo, &workspace, &pending)?;
        total.restored.extend(report.restored);
        total.removed.extend(report.removed);
    }
    ensure!(!total.restored.is_empty() || !total.removed.is_empty(), NOTHING_LEFT);
    Ok(total)
}

/// The file a checkpoint refers to, checked the same way write_file checks it: inside the workspace, at its real
/// path (checkpoints record where a file really is, so no symbolic link is left in it).
fn target(workspace: &Path, relative: &str) -> Result<PathBuf> {
    let relative = Path::new(relative);
    ensure!(
        relative.components().all(|part| matches!(part, std::path::Component::Normal(_))),
        "checkpoint path is not a plain workspace path"
    );
    let full = workspace.join(relative);
    let parent = full.parent().context("bad path")?.canonicalize().context("its folder is gone")?;
    ensure!(parent.starts_with(workspace), "checkpoint path leads outside the workspace");
    Ok(parent.join(full.file_name().context("bad path")?))
}

/// The file's folder no longer exists, and the nearest folder above it that does is inside the workspace.
fn folder_gone_inside(workspace: &Path, relative: &str) -> bool {
    let relative = Path::new(relative);
    if !relative.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
        return false;
    }
    let mut folder = workspace.join(relative);
    while folder.pop() {
        match fs::symlink_metadata(&folder) {
            Ok(meta) if meta.is_dir() => return folder.canonicalize().is_ok_and(|real| real.starts_with(workspace)),
            Ok(_) => return false,
            Err(_) => continue,
        }
    }
    false
}

fn current_sha(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            // Other names the file may have gained since (hard links) do not matter: undo replaces this name only.
            ensure!(!meta.file_type().is_symlink() && meta.is_file(), "it is no longer a plain file");
            Ok(Some(sha(&fs::read(path)?)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Undo every change not yet undone, newest first. Checks all files first and changes nothing if any of them
/// was modified after the model wrote it.
pub fn undo_all(undo: &Path, workspace: &Path) -> Result<UndoReport> {
    undo_matching(undo, workspace, |_| true)
}

/// Roll back only the checkpoints belonging to one patch, never adjacent tool calls.
pub(crate) fn undo_matching(undo: &Path, workspace: &Path, select: impl Fn(u32) -> bool) -> Result<UndoReport> {
    let workspace = workspace.canonicalize()?;
    let pending = selected(undo, select)?;
    ensure!(!pending.is_empty(), "there is nothing to undo");
    validate_undo(undo, &workspace, &pending, &mut Default::default())?;
    restore(undo, &workspace, &pending).context("rollback incomplete, inspect file changes")
}

fn selected(undo: &Path, select: impl Fn(u32) -> bool) -> Result<Vec<Checkpoint>> {
    Ok(list(undo)?
        .into_iter()
        .filter(|c| select(c.seq) && !undo.join(format!("{}.undone", c.seq)).exists())
        .rev()
        .collect())
}

fn validate_undo(
    undo: &Path,
    workspace: &Path,
    pending: &[Checkpoint],
    expected: &mut std::collections::HashMap<PathBuf, Option<String>>,
) -> Result<()> {
    // Simulate newest-first: each file must hold what the latest pending checkpoint wrote, and after undoing that
    // one it holds its "before", which the next older checkpoint for the same file must have written.
    for checkpoint in pending {
        // A file whose folder was deleted with it (bash `rm -r`) is simply absent; its folder is recreated below.
        let path = match target(workspace, &checkpoint.path) {
            Ok(path) => Some(path),
            Err(_) if folder_gone_inside(workspace, &checkpoint.path) => None,
            Err(error) => return Err(error.context(format!("cannot undo {}", checkpoint.path))),
        };
        let key = workspace.join(&checkpoint.path);
        let now = match (expected.get(&key), &path) {
            (Some(state), _) => state.clone(),
            (None, Some(path)) => current_sha(path).with_context(|| format!("cannot undo {}", checkpoint.path))?,
            (None, None) => None,
        };
        let wanted = (!checkpoint.deleted).then(|| checkpoint.after_sha.clone());
        if now != wanted {
            bail!(
                "{} was changed after the model wrote it; nothing was undone (undo would overwrite those changes)",
                checkpoint.path
            );
        }
        if checkpoint.existed {
            let before = fs::read(undo.join(format!("{}.before", checkpoint.seq)))?;
            ensure!(sha(&before) == checkpoint.before_sha, "the saved copy of {} is damaged", checkpoint.path);
        }
        expected.insert(key, checkpoint.existed.then(|| checkpoint.before_sha.clone()));
    }
    Ok(())
}

fn restore(undo: &Path, workspace: &Path, pending: &[Checkpoint]) -> Result<UndoReport> {
    let mut report = UndoReport::default();
    for checkpoint in pending {
        if checkpoint.deleted
            && let Some(parent) = Path::new(&checkpoint.path).parent()
        {
            // The deleted file's folder may be gone too; recreate it inside the workspace.
            fs::create_dir_all(workspace.join(parent))?;
        }
        let path = target(workspace, &checkpoint.path)?;
        ensure!(
            current_sha(&path)? == (!checkpoint.deleted).then(|| checkpoint.after_sha.clone()),
            "{} changed during undo; stopped before overwriting it",
            checkpoint.path
        );
        if checkpoint.existed {
            let before = fs::read(undo.join(format!("{}.before", checkpoint.seq)))?;
            ensure!(sha(&before) == checkpoint.before_sha, "the saved copy of {} is damaged", checkpoint.path);
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("bad checkpoint path")?)?;
            tmp.write_all(&before)?;
            tmp.as_file().set_permissions(std::os::unix::fs::PermissionsExt::from_mode(checkpoint.mode & 0o777))?;
            tmp.as_file().sync_all()?;
            tmp.persist(&path)?;
            if !report.restored.contains(&checkpoint.path) {
                report.restored.push(checkpoint.path.clone());
            }
        } else {
            fs::remove_file(&path)?;
            report.removed.push(checkpoint.path.clone());
            // Folders made for this file go too, innermost first, but only while empty and still real folders.
            for dir in checkpoint.created_dirs.iter().rev() {
                let relative = Path::new(dir);
                if relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                    && fs::symlink_metadata(workspace.join(relative)).is_ok_and(|meta| meta.is_dir())
                {
                    let _ = fs::remove_dir(workspace.join(relative));
                }
            }
        }
        write_new(&undo.join(format!("{}.undone", checkpoint.seq)), b"")?;
    }
    Ok(report)
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn counting_and_showing_changes_reads_only_what_it_must() {
        let dir = tempfile::tempdir().unwrap();
        let undo = dir.path().join("undo");
        assert_eq!(pending(&undo), 0);
        record(&undo, Path::new("a.txt"), Some((b"one\n", 0o644)), b"two\n").unwrap();
        record(&undo, Path::new("b.png"), Some((b"PNG\0\x01", 0o644)), b"PNG\0\x02").unwrap();
        record_delete(&undo, Path::new("c.txt"), (b"gone\n", 0o644)).unwrap();
        let mut seen = Seen::default();
        let diffs: Vec<String> = seen.changes(&undo).iter().map(|change| change.diff.clone()).collect();
        assert!(diffs[0].contains("-one") && diffs[0].contains("+two") && diffs[2].contains("-gone"), "{diffs:?}");
        assert_eq!(diffs[1], "binary change to b.png\n");
        // The count needs no contents at all, and an unchanged folder is not read again.
        for name in ["1.before", "1.after"] {
            fs::write(undo.join(name), "other\n").unwrap();
        }
        assert_eq!((pending(&undo), seen.changes(&undo)[0].diff.as_str()), (3, diffs[0].as_str()));
        write_new(&undo.join("3.undone"), b"").unwrap();
        assert_eq!(pending(&undo), 2);
        assert!(seen.changes(&undo)[2].undone);
        seen.keep(&[]);
        assert!(seen.0.is_empty());
    }
}
