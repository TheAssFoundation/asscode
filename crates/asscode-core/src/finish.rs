//! The finish check (AC-42, the owner's rule): when a chat says it is finished, AssCode compares that with the project's
//! BACKLOG.md. Open items this chat names send the model back to work, at most [`MAX_SENDS`] times in a row; then the
//! owner is asked. A project without a BACKLOG.md finishes as before.
//!
//! The shipping check (the owner's rule of 1 January 2027): after the tests pass, commit, push and install locally, every
//! time. A chat whose changes to a project with [`SHIP`] are not in that script's receipt is sent back the same way.
//!
//! How an item is tied to a chat: the chat's own messages (the owner's and the model's) name its id, such as AC-31.
//! Items that only other chats name do not hold this chat up. A row whose cell count differs from its header is
//! skipped (its status cannot be read safely), so it never holds a chat up either.

use crate::{
    chat::{self, Chat},
    isolation::git,
};
use anyhow::Result;
use asscode_policy::profile::Profile;
use asscode_store::questions::{self, Ask, Choice};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// How many times in a row a chat is sent back to open items before the owner is asked.
pub const MAX_SENDS: u32 = 3;
/// File in the chat's folder: how many times the chat has been sent back since the owner last wrote.
pub const SENDS: &str = "finish-checks";
/// The script that tests, commits, pushes and installs a project. A project that has it is finished only once shipped.
pub const SHIP: &str = "scripts/ship.sh";
/// The script's receipt in the repository's .git folder: the last commit that went all the way.
pub const SHIPPED: &str = "asscode-shipped";
/// The statuses that count as still open (the owner's rule: unverified work stays outstanding).
const OPEN: [&str; 4] = ["Pending", "In Progress", "Blocked", "Implemented but Unverified"];

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub status: String,
    pub requirement: String,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    /// Nothing open that this chat names: the chat finishes.
    Finish,
    /// Send the model back with this text.
    Send(String),
    /// Sent back [`MAX_SENDS`] times already: ask the owner about these.
    Ask(Vec<Item>),
}

/// Column positions of a BACKLOG.md table, from its header row.
struct Columns {
    id: usize,
    requirement: usize,
    status: usize,
    len: usize,
}

/// The rows of every table in `text` whose status is still open, read by the header's column names.
pub fn open_items(text: &str) -> Vec<Item> {
    let mut columns: Option<Columns> = None;
    let mut items = Vec::new();
    for line in text.lines().map(str::trim) {
        if !line.starts_with('|') {
            columns = None;
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.first() == Some(&"Id") {
            let find = |name: &str| cells.iter().position(|cell| *cell == name);
            columns = match (find("Id"), find("Requirement"), find("Status")) {
                (Some(id), Some(requirement), Some(status)) => {
                    Some(Columns { id, requirement, status, len: cells.len() })
                }
                _ => None,
            };
            continue;
        }
        // The separator row (|---|---|).
        if cells.iter().all(|cell| !cell.is_empty() && cell.chars().all(|c| c == '-' || c == ':')) {
            continue;
        }
        let Some(columns) = columns.as_ref() else { continue };
        if cells.len() != columns.len {
            continue;
        }
        let status = cells[columns.status];
        if OPEN.iter().any(|open| status.starts_with(open)) && !cells[columns.id].is_empty() {
            items.push(Item {
                id: cells[columns.id].to_owned(),
                status: status.to_owned(),
                requirement: cells[columns.requirement].to_owned(),
            });
        }
    }
    items
}

/// Whether `text` names the id as a whole word: AC-1 is not named by AC-11 or AC-17.1, but is by "AC-1." and "(AC-1)".
fn names(text: &str, id: &str) -> bool {
    let mut from = 0;
    while let Some(found) = text[from..].find(id) {
        let start = from + found;
        let end = start + id.len();
        let before_ok = text[..start].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let rest = &text[end..];
        let after_ok = match rest.chars().next() {
            None => true,
            Some(c) if c.is_alphanumeric() => false,
            // "AC-17.1" is another id; "AC-17." at the end of a sentence is this one.
            Some('.') => !rest[1..].starts_with(|c: char| c.is_ascii_digit()),
            Some(_) => true,
        };
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}

fn prompt(open: &[Item]) -> String {
    let list: Vec<String> = open
        .iter()
        .map(|item| {
            format!("- {} ({}): {}", item.id, item.status, item.requirement.chars().take(200).collect::<String>())
        })
        .collect();
    format!(
        "[AssCode, finish check] You said this chat is finished, but these items of the project's BACKLOG.md that this \
         chat names are still open:\n{}\n\nDo not report the chat as finished yet. Carry on with them. Where one is \
         really done, record its evidence and set its status in BACKLOG.md; only the owner decides that an item is \
         done. Then report the status of each item.",
        list.join("\n")
    )
}

/// The decision for a chat that says it is finished. `backlog` is the project's BACKLOG.md text (None = no such file),
/// `transcript` the chat's messages and `sent` how many times the chat was already sent back in a row.
pub fn decide(backlog: Option<&str>, transcript: &str, sent: u32) -> Decision {
    let Some(text) = backlog else { return Decision::Finish };
    let open: Vec<Item> = open_items(text).into_iter().filter(|item| names(transcript, &item.id)).collect();
    if open.is_empty() {
        Decision::Finish
    } else if sent >= MAX_SENDS {
        Decision::Ask(open)
    } else {
        Decision::Send(prompt(&open))
    }
}

/// The project folder with a BACKLOG.md among the chat's policy folders, and that file's text.
fn backlog(policy: &Path) -> Option<(PathBuf, String)> {
    let (profile, _) = Profile::load(policy).ok()?;
    profile.folders.iter().find_map(|folder| {
        let text = fs::read_to_string(folder.join("BACKLOG.md")).ok()?;
        Some((folder.clone(), text))
    })
}

/// What this chat changed in a project with [`SHIP`] and has not shipped: the project and what is missing. Only the chat's
/// own files count, as its file tools recorded them; ignored files and other chats' work never hold it up.
fn unshipped(store: &Path, id: &str, policy: &Path) -> Option<(PathBuf, &'static str)> {
    let (profile, _) = Profile::load(policy).ok()?;
    let mut changed: Vec<PathBuf> = chat::turns(store, id)
        .iter()
        .flat_map(|(_, turn)| asscode_mcp::changes::changes(&turn.join("undo")).unwrap_or_default())
        .filter(|change| !change.undone)
        .map(|change| profile.workspace.join(change.checkpoint.path))
        .collect();
    changed.sort();
    changed.dedup();
    profile.folders.iter().find_map(|folder| {
        if !folder.join(SHIP).is_file() {
            return None;
        }
        let inside = changed.iter().filter_map(|path| path.strip_prefix(folder).ok()?.to_str());
        let files: Vec<&str> =
            inside.filter(|path| git(folder, &["check-ignore", "-q", "--", path]).is_err()).collect();
        if files.is_empty() {
            return None;
        }
        let about = |args: &[&'static str]| git(folder, &[args, &["--"], &files].concat());
        // A repository that cannot be read is not called shipped.
        if about(&["status", "--porcelain", "--untracked-files=all"]).map_or(true, |changes| !changes.is_empty()) {
            return Some((folder.clone(), "changes of this chat are not committed"));
        }
        let receipt = git(folder, &["rev-parse", "--git-common-dir"])
            .and_then(|dir| Ok(fs::read_to_string(folder.join(dir).join(SHIPPED))?))
            .unwrap_or_default();
        let shipped = about(&["log", "-1", "--format=%H"]).is_ok_and(|last| {
            last.is_empty() || git(folder, &["merge-base", "--is-ancestor", &last, receipt.trim()]).is_ok()
        });
        (!shipped).then(|| (folder.clone(), "changes of this chat are committed but not pushed and installed"))
    })
}

fn ship_prompt(project: &Path, missing: &str) -> String {
    format!(
        "[AssCode, finish check] You said this chat is finished, but {missing} ({}).\n\nThe owner's rule: after the tests \
         pass, commit, push to GitHub and install locally, every time. Run {SHIP} \"commit message\" there with a \
         desktop command in the background: it does all of it in that order and stops at the first failure. If a check \
         fails, fix the cause; never skip a check. A file that only served the work is not committed: put it in the trash \
         (gio trash FILE), and never empty the trash. The install opens a password window for the owner. Do not touch the \
         AUR unless the owner asked for it. Then report what was shipped.",
        project.display()
    )
}

fn sent_so_far(path: &Path) -> u32 {
    fs::read_to_string(path).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// Called when a chat has nothing queued and says it is finished. Some(text) = send the model back with that text;
/// None = the chat may finish (a note tells the owner when it was asked about open items).
pub fn check(store: &Path, id: &str, chat: &Chat) -> Result<Option<String>> {
    let found = chat.policy.as_deref().and_then(backlog);
    let transcript: Vec<String> = chat::messages(store, id).into_iter().map(|message| message.text).collect();
    let path = chat::dir(store, id)?.join(SENDS);
    let sent = sent_so_far(&path);
    let text = found.as_ref().map(|(_, text)| text.as_str());
    match decide(text, &transcript.join("\n"), sent) {
        Decision::Finish => {
            if let Some((project, missing)) = chat.policy.as_deref().and_then(|policy| unshipped(store, id, policy)) {
                if sent < MAX_SENDS {
                    asscode_store::storage::write_atomic(&path, (sent + 1).to_string().as_bytes())?;
                    return Ok(Some(ship_prompt(&project, missing)));
                }
                chat::note(
                    store,
                    id,
                    &format!("Finish check: not shipped after {MAX_SENDS} tries, {missing} ({}).", project.display()),
                )?;
            }
            let _ = fs::remove_file(&path);
            Ok(None)
        }
        Decision::Send(prompt) => {
            asscode_store::storage::write_atomic(&path, (sent + 1).to_string().as_bytes())?;
            Ok(Some(prompt))
        }
        Decision::Ask(open) => {
            let _ = fs::remove_file(&path);
            let ids: Vec<&str> = open.iter().map(|item| item.id.as_str()).collect();
            let origin = found.map(|(folder, _)| folder).unwrap_or_default();
            let ask = Ask {
                question: format!(
                    "This chat says it is finished, but {} item(s) it names are still open after {MAX_SENDS} tries: {}. \
                     Was it finished?",
                    ids.len(),
                    ids.join(", ")
                ),
                options: vec![
                    Choice {
                        label: "Finished, the items stay open (Recommended)".into(),
                        description: "The chat ends. The items stay open in BACKLOG.md.".into(),
                    },
                    Choice {
                        label: "Not finished, I will send a message".into(),
                        description: "The chat ends here. Send a message in the chat to go on.".into(),
                    },
                ],
                multiple: false,
            };
            let asked = questions::ask_all(store, vec![ask], &origin);
            let said = match asked {
                Ok(_) => "AssCode asked you about it in a question.".to_owned(),
                Err(error) => format!("AssCode could not ask you ({error:#}); the items stay open."),
            };
            chat::note(store, id, &format!("Finish check: open items remain after {MAX_SENDS} sends. {said}"))?;
            Ok(None)
        }
    }
}

/// The owner wrote to the chat: the count of sends in a row starts again.
pub fn owner_wrote(store: &Path, id: &str) {
    if let Ok(dir) = chat::dir(store, id) {
        let _ = fs::remove_file(dir.join(SENDS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "# Backlog\n\n## Open\n\n| Id | Requested | Requirement | Status | What remains |\n\
        |---|---|---|---|---|\n\
        | AC-1 | 2026-12-28 | first | Pending | x |\n\
        | AC-11 | 2026-12-25 | second | Verified | x |\n\
        | AC-17.1 | 2026-12-26 | third | Implemented but Unverified | x |\n\
        | AC-31 | 2026-12-28 | fourth | In Progress | x |\n\
        | AC-45 | 2026-12-28 | fifth | Owner Deferred | x |\n\
        | AC-46 | 2026-12-28 | broken | Pending | x | extra cell |\n";

    #[test]
    fn only_open_rows_of_a_table_are_read() {
        let ids: Vec<String> = open_items(TABLE).into_iter().map(|item| item.id).collect();
        assert_eq!(ids, ["AC-1", "AC-17.1", "AC-31"]);
    }

    #[test]
    fn ids_are_matched_as_whole_words() {
        assert!(names("see AC-1.", "AC-1"));
        assert!(names("(AC-17) is ok", "AC-17"));
        assert!(names("AC-1", "AC-1"));
        assert!(!names("AC-11 done", "AC-1"));
        assert!(!names("AC-17.1 done", "AC-17"));
        assert!(!names("XAC-1", "AC-1"));
    }

    #[test]
    fn a_chat_is_sent_back_only_for_open_items_it_names() {
        assert_eq!(decide(None, "I did AC-1", 0), Decision::Finish);
        assert_eq!(decide(Some(TABLE), "nothing named here", 0), Decision::Finish);
        // Another chat's open item does not hold this one.
        assert_eq!(decide(Some(TABLE), "AC-11 and AC-45 only", 0), Decision::Finish);
        match decide(Some(TABLE), "I finished AC-1", 0) {
            Decision::Send(text) => {
                assert!(text.starts_with("[AssCode, finish check]"));
                assert!(text.contains("- AC-1 (Pending): first"));
                assert!(!text.contains("AC-31"));
            }
            other => panic!("expected a send, got {other:?}"),
        }
        assert!(matches!(decide(Some(TABLE), "AC-1", MAX_SENDS - 1), Decision::Send(_)));
        assert!(matches!(decide(Some(TABLE), "AC-1", MAX_SENDS), Decision::Ask(items) if items.len() == 1));
    }

    /// The owner's rule of 1 January 2027: work on a project with scripts/ship.sh is finished only when it is shipped.
    #[test]
    fn a_chat_that_changed_a_shipping_project_is_sent_back_until_it_is_shipped() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (store, project) = (tmp.path().join("store"), tmp.path().join("project"));
        fs::create_dir_all(project.join("scripts"))?;
        fs::write(project.join("code.rs"), "old\n")?;
        fs::write(project.join(".gitignore"), "dist/\n")?;
        let git = |args: &[&str]| crate::isolation::git(&project, args).unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        let policy = tmp.path().join("policy.toml");
        fs::write(&policy, format!("version = 1\nfolders = [{:?}]\n", project.display().to_string()))?;
        let chat = chat::create(&store, asscode_providers::Provider::Claude, None, Some(policy))?;
        chat::send(&store, &chat.id, "improve the code")?;
        let undo = chat::dir(&store, &chat.id)?.join("turns/1/undo");
        fs::create_dir_all(&undo)?;
        let change = |path: &str, text: &str| {
            fs::create_dir_all(project.join(path).parent().unwrap()).unwrap();
            fs::write(project.join(path), text).unwrap();
            asscode_mcp::changes::record(&undo, Path::new(path), None, text.as_bytes()).unwrap();
        };
        let asked = || check(&store, &chat.id, &chat).unwrap();
        // A project without the script finishes as before.
        change("code.rs", "new\n");
        assert_eq!(asked(), None);
        // With it, the chat is sent back while its change is not committed.
        fs::write(project.join("scripts/ship.sh"), "#!/bin/bash\n")?;
        git(&["add", "scripts"]);
        git(&["commit", "-qm", "ship script"]);
        let text = asked().expect("sent back");
        assert!(text.contains("scripts/ship.sh") && text.contains("not committed") && text.contains("AUR"), "{text}");
        // Committed is not enough: pushed and installed is what the script's receipt says.
        git(&["commit", "-qam", "new code"]);
        assert!(asked().expect("sent back").contains("not pushed and installed"));
        fs::write(project.join(".git").join(SHIPPED), git(&["rev-parse", "HEAD"]))?;
        assert_eq!(asked(), None);
        // Another chat's later, unshipped work and this chat's ignored files do not hold it up.
        fs::write(project.join("other.rs"), "x")?;
        git(&["add", "other.rs"]);
        git(&["commit", "-qm", "somebody else"]);
        change("dist/page.html", "x");
        assert_eq!(asked(), None);
        // Sent back at most three times, then the owner is asked.
        change("code.rs", "newer\n");
        for _ in 0..MAX_SENDS {
            assert!(asked().is_some());
        }
        assert_eq!(asked(), None);
        assert!(chat::messages(&store, &chat.id).iter().any(|m| m.text.contains("not shipped")));
        Ok(())
    }

    /// A real chat in a real store, with a policy file that names a project folder holding a BACKLOG.md.
    #[test]
    fn a_chat_is_sent_back_three_times_then_the_owner_is_asked() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = tmp.path().join("store");
        let project = tmp.path().join("project");
        fs::create_dir_all(&project)?;
        fs::write(project.join("BACKLOG.md"), TABLE)?;
        let policy = tmp.path().join("policy.toml");
        fs::write(&policy, format!("version = 1\nfolders = [{:?}]\n", project.display().to_string()))?;
        let chat = chat::create(&store, asscode_providers::Provider::Claude, None, Some(policy))?;
        chat::send(&store, &chat.id, "work on AC-1")?;
        for _ in 0..MAX_SENDS {
            let sent = check(&store, &chat.id, &chat)?.expect("sent back");
            assert!(sent.contains("- AC-1 (Pending)"));
        }
        // The fourth time the chat may finish, and the owner is asked.
        assert_eq!(check(&store, &chat.id, &chat)?, None);
        let messages = chat::messages(&store, &chat.id);
        assert!(
            messages
                .iter()
                .any(|m| m.text.starts_with("Finish check: open items remain") && m.text.contains("asked you")),
            "{:?}",
            messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>()
        );
        // Once the owner writes again, the count starts over.
        chat::send(&store, &chat.id, "still AC-1")?;
        assert!(check(&store, &chat.id, &chat)?.is_some());
        Ok(())
    }
}
