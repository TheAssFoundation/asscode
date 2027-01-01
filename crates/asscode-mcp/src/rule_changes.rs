//! Rule-file changes waiting for the owner. A model may not change the rules it works under on its own: a write to a
//! rule file (AGENTS.md, CLAUDE.md, ...) becomes a proposal with the exact new contents and a diff, shown on the
//! Approvals page. Allow applies it (as an undoable change of the job or chat that proposed it), Deny drops it.
//! `STORE/rule-changes/<id>.json` while waiting; the outcome in `<id>.done.json`.
use crate::changes;
use anyhow::{Context, Result, bail, ensure};
use asscode_store::storage::write_new;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Proposal {
    pub id: String,
    /// The rule file (absolute, real path).
    pub path: PathBuf,
    /// The same path as the model named it (relative to its folders), for showing.
    pub shown: String,
    /// The file's contents when the change was proposed (sha-256); None when it did not exist.
    pub before_sha: Option<String>,
    pub after: String,
    pub diff: String,
    /// Where the applied change is recorded, so the proposing job or chat can undo it, and its path there.
    pub undo: PathBuf,
    pub undo_relative: PathBuf,
    pub time: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Outcome {
    pub applied: bool,
    pub note: String,
}

fn dir(store: &Path) -> PathBuf {
    store.join("rule-changes")
}

fn valid_id(id: &str) -> bool {
    id.len() <= 40 && id.starts_with('r') && id.len() > 1 && id[1..].bytes().all(|byte| byte.is_ascii_digit())
}

/// Record a proposed rule change; returns its id. `before` is the file's current contents (None: a new file).
pub fn propose(
    store: &Path,
    path: &Path,
    shown: &str,
    before: Option<&[u8]>,
    after: &[u8],
    undo: &Path,
    undo_relative: &Path,
) -> Result<String> {
    ensure!(path.is_absolute(), "the rule file must be an absolute path");
    let after = std::str::from_utf8(after).context("rule files are text: the new contents are not UTF-8")?;
    let before_text = before.map(|bytes| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default();
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let id = format!("r{}", time.as_nanos());
    let proposal = Proposal {
        id: id.clone(),
        path: path.to_path_buf(),
        shown: shown.to_owned(),
        before_sha: before.map(changes::sha),
        after: after.to_owned(),
        diff: changes::unified_text(shown, &before_text, after),
        undo: undo.to_path_buf(),
        undo_relative: undo_relative.to_path_buf(),
        time: time.as_secs(),
    };
    fs::create_dir_all(dir(store))?;
    write_new(&dir(store).join(format!("{id}.json")), &serde_json::to_vec(&proposal)?)?;
    Ok(id)
}

/// Proposals waiting for the owner, oldest first.
pub fn pending(store: &Path) -> Vec<Proposal> {
    let mut found: Vec<Proposal> = fs::read_dir(dir(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.ends_with(".json") && !name.ends_with(".done.json"))
        })
        .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path()).ok()?).ok())
        .collect();
    found.sort_by_key(|proposal| (proposal.time, proposal.id.clone()));
    found
}

/// The outcome of a decided proposal, if any.
pub fn outcome(store: &Path, id: &str) -> Option<Outcome> {
    valid_id(id).then_some(())?;
    serde_json::from_slice(&fs::read(dir(store).join(format!("{id}.done.json"))).ok()?).ok()
}

/// The owner's decision. Allow writes the proposed contents (refused when the file changed since the proposal, so an
/// edit of the owner's is never overwritten) and records the change where the proposing job or chat can undo it.
pub fn decide(store: &Path, id: &str, allow: bool) -> Result<Outcome> {
    ensure!(valid_id(id), "no such rule change");
    let path = dir(store).join(format!("{id}.json"));
    let proposal: Proposal =
        serde_json::from_slice(&fs::read(&path).context("that rule change is no longer waiting")?)?;
    let outcome = if allow {
        match apply(&proposal) {
            Ok(linked) => Outcome {
                applied: true,
                note: format!(
                    "{} changed as proposed (it can be undone with the job's or chat's changes){}",
                    proposal.shown,
                    if linked { "; the file has other hard-linked names, which keep the old text" } else { "" }
                ),
            },
            Err(error) => Outcome { applied: false, note: format!("not applied: {error:#}") },
        }
    } else {
        Outcome { applied: false, note: "denied by the owner".into() }
    };
    write_new(&dir(store).join(format!("{id}.done.json")), &serde_json::to_vec(&outcome)?)?;
    fs::remove_file(path)?;
    Ok(outcome)
}

/// Write an allowed proposal. True when the file had other hard-linked names: this name is replaced, so they keep the
/// old text (a link count is never a reason to refuse; the owner is told instead).
fn apply(proposal: &Proposal) -> Result<bool> {
    let target = &proposal.path;
    let parent = target.parent().context("bad rule file path")?;
    let mut linked = false;
    let before = match fs::symlink_metadata(target) {
        Ok(meta) => {
            ensure!(!meta.file_type().is_symlink() && meta.is_file(), "it is no longer a plain file");
            linked = std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
            Some((fs::read(target)?, std::os::unix::fs::MetadataExt::mode(&meta)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if before.as_ref().map(|(bytes, _)| changes::sha(bytes)) != proposal.before_sha {
        bail!("the file changed after the model proposed this, so it was not overwritten");
    }
    changes::record(
        &proposal.undo,
        &proposal.undo_relative,
        before.as_ref().map(|(bytes, mode)| (bytes.as_slice(), *mode)),
        proposal.after.as_bytes(),
    )
    .context("could not save an undo checkpoint, so nothing was written")?;
    let mode = before.as_ref().map_or(0o644, |(_, mode)| mode & 0o777);
    let temporary = parent.join(format!(".asscode-rule-{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(mode).custom_flags(libc::O_NOFOLLOW).open(&temporary)?;
    file.write_all(proposal.after.as_bytes())?;
    file.sync_all()?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    fs::rename(&temporary, target)?;
    Ok(linked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_changes_apply_once_denied_ones_never_and_owner_edits_win() {
        let dir = tempfile::tempdir().unwrap();
        let (store, project, undo) = (dir.path().join("store"), dir.path().join("project"), dir.path().join("undo"));
        fs::create_dir_all(&project).unwrap();
        let rules = project.join("AGENTS.md");
        fs::write(&rules, "- Use 4 spaces.\n").unwrap();
        let before = fs::read(&rules).unwrap();
        let id = propose(&store, &rules, "AGENTS.md", Some(&before), b"- Use tabs.\n", &undo, Path::new("AGENTS.md"))
            .unwrap();
        assert_eq!(pending(&store).len(), 1);
        assert!(
            pending(&store)[0].diff.contains("-- Use 4 spaces.") && pending(&store)[0].diff.contains("+- Use tabs.")
        );
        assert_eq!(
            fs::read_to_string(&rules).unwrap(),
            "- Use 4 spaces.\n",
            "nothing changes before the owner decides"
        );
        assert!(decide(&store, &id, true).unwrap().applied);
        assert_eq!(fs::read_to_string(&rules).unwrap(), "- Use tabs.\n");
        assert!(pending(&store).is_empty() && outcome(&store, &id).unwrap().applied);
        assert_eq!(changes::list(&undo).unwrap().len(), 1, "the applied change can be undone");
        assert!(decide(&store, &id, true).is_err(), "decided once");
        let denied = propose(
            &store,
            &rules,
            "AGENTS.md",
            Some(b"- Use tabs.\n"),
            b"- Anything goes.\n",
            &undo,
            Path::new("AGENTS.md"),
        )
        .unwrap();
        assert!(!decide(&store, &denied, false).unwrap().applied);
        assert_eq!(fs::read_to_string(&rules).unwrap(), "- Use tabs.\n");
        let stale = propose(
            &store,
            &rules,
            "AGENTS.md",
            Some(b"- Use tabs.\n"),
            b"- Something.\n",
            &undo,
            Path::new("AGENTS.md"),
        )
        .unwrap();
        fs::write(&rules, "- The owner's own edit.\n").unwrap();
        let result = decide(&store, &stale, true).unwrap();
        assert!(!result.applied && result.note.contains("changed after"), "{result:?}");
        assert_eq!(fs::read_to_string(&rules).unwrap(), "- The owner's own edit.\n");
        assert!(decide(&store, "../../x", true).is_err());
    }
}
