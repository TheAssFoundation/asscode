//! Owner input travels over private attempt/turn files, never through the writable project.
//! A note is claimed once, at a tool-result boundary, or carried into the next prompt.
use super::*;

/// Said at every point where a model takes up work it did not just begin itself: the continuation of a cut-off turn,
/// a message after a stopped or failed turn, a job tried again, a correction from the owner in the middle of a turn.
/// The rules are in the instructions of every start; this makes the model hold the work in flight against them
/// before it carries on (28 Dec 2026: a continued turn went on with a kernel build on the drive and read the rule
/// about builds in RAM only later).
pub const RULES_FIRST: &str = "Rule check first: before you carry on, hold the work in flight against the owner's rules \
in your instructions. They apply to what was begun earlier too, by you or by an earlier attempt: builds run in the RAM \
sandbox (ram_scope: build), not through desktop commands and not on the drive; the project's BACKLOG.md comes first; \
what the rules say must not be touched stays untouched. Stop or redo whatever breaks a rule, and say in your report \
what you found.";

/// With this private input file, AssCode itself drives the model loop and
/// reserves prompt space for the owner separately from bounded tool output.
pub const LOCAL_INPUT: &str = "local-owner-input.txt";

pub fn steer(dir: &Path, message: &str) -> Result<()> {
    let message = message.trim();
    ensure!(
        !message.is_empty() && message.chars().count() <= 2000 && !message.contains('\0'),
        "give a correction of 1–2,000 characters"
    );
    let _lock = input_lock(dir)?;
    ensure!(!dir.join("input-closed").exists(), "the job just stopped taking corrections; review its result");
    let inbox = dir.join("steering");
    fs::create_dir_all(&inbox)?;
    let mut note = tempfile::NamedTempFile::new_in(&inbox)?;
    note.write_all(message.as_bytes())?;
    note.as_file().sync_all()?;
    let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    note.persist_noclobber(inbox.join(format!("{id}.pending")))?;
    Ok(())
}

// Serialize the final check for undelivered notes with the desktop's submit.
fn input_lock(dir: &Path) -> Result<File> {
    let guard = File::open(dir)?;
    guard.lock()?;
    Ok(guard)
}

pub fn close_job(dir: &Path) -> Result<()> {
    let _lock = input_lock(dir)?;
    File::create_new(dir.join("input-closed"))?;
    Ok(())
}

fn notes(dir: &Path, all: bool) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir.join("steering"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "pending" || all && ext == "sent"))
        .collect();
    files.sort();
    files
}

pub fn pending(dir: &Path) -> Vec<PathBuf> {
    notes(dir, false)
}

pub fn history(dir: &Path) -> Vec<String> {
    notes(dir, true).into_iter().filter_map(|p| fs::read_to_string(p).ok()).collect()
}

pub fn sent(dir: &Path) -> Vec<String> {
    notes(dir, true)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "sent"))
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect()
}

pub fn acknowledge(files: &[PathBuf]) {
    for path in files {
        let _ = fs::rename(path, path.with_extension("sent"));
    }
}

pub fn status(dir: &Path) -> Option<&'static str> {
    let notes = notes(dir, true);
    if notes.iter().any(|p| p.extension().is_some_and(|ext| ext == "pending")) {
        Some("Correction pending: next tool result or next turn.")
    } else {
        (!notes.is_empty()).then_some("Correction sent to the agent.")
    }
}

/// Namespace detached jobs by chat or task and the active policy. A change of
/// project or isolated checkout must not pull another overlay into this attempt.
pub(crate) fn scope(store: &Path, dir: &Path, fingerprint: &str) -> String {
    let key = if dir.parent().is_some_and(|p| p == store.join("attempts")) {
        fs::read_to_string(dir.join("task")).ok().map(|key| format!("task:{key}"))
    } else {
        dir.strip_prefix(store.join("chats"))
            .ok()
            .and_then(|p| p.components().next())
            .map(|c| format!("chat:{}", c.as_os_str().to_string_lossy()))
    };
    changes::sha(format!("{}\n{fingerprint}", key.unwrap_or_else(|| format!("run:{}", dir.display()))).as_bytes())
}

impl AssCodeTools {
    pub(super) fn run_dir(&self) -> &Path {
        self.state.undo.parent().expect("audit has a parent")
    }

    pub(super) fn job_index(&self) -> PathBuf {
        self.state.store.join("job-index").join(&self.state.scope)
    }

    /// Discovery never collects results. Only bash_job status may apply changes.
    pub(super) fn jobs(&self, notify: bool) -> Vec<String> {
        let mut files: Vec<_> = fs::read_dir(self.job_index())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|id| background::valid_id(id))
            .collect();
        files.sort_by_key(|s| std::cmp::Reverse((s.len(), s.clone())));
        let mut lines = Vec::new();
        let mut history = Vec::new();
        for id in files {
            let root = background::jobs_dir(&self.state.store).join(&id);
            if !root.is_dir() || notify && root.join("notified").exists() {
                continue;
            }
            let done =
                fs::read(root.join("done.json")).ok().and_then(|b| serde_json::from_slice::<background::Done>(&b).ok());
            let collected = root.join("applied.txt").exists();
            let state = if let Some(result) = done {
                let outcome = if result.stopped {
                    "stopped".into()
                } else if result.timed_out {
                    "timed out".into()
                } else if !result.error.is_empty() {
                    "could not run".into()
                } else if let Some(code) = result.code {
                    format!("exit {code}")
                } else {
                    "stopped".into()
                };
                if notify && (File::create_new(root.join("notified")).is_err() || collected) {
                    continue;
                }
                format!("finished: {outcome}, {}", if collected { "collected" } else { "collect with bash_job" })
            } else if background::runner(&root).is_some() {
                if notify {
                    continue;
                }
                "running".into()
            } else if notify {
                // Its process is gone and it left no result: a restart of the computer or of AssCode ended it. Told once,
                // like a finished job: until 1.0.46 a chat only found out by asking for each job (owner, 29 Dec 2026).
                if !gone(&root) || File::create_new(root.join("notified")).is_err() {
                    continue;
                }
                "interrupted, no result: its process is gone (a restart of the computer or of AssCode ends background \
                 jobs). Nothing more will come from it; start it again if its work is still needed"
                    .into()
            } else {
                "interrupted, no result".into()
            };
            let label = fs::read_to_string(self.job_index().join(&id)).unwrap_or_default();
            let entry = format!("{id}: {state} — {label}");
            if collected {
                history.push(entry);
            } else {
                lines.push(entry);
            }
            if notify && lines.len() == 5 {
                break;
            }
        }
        lines.extend(history);
        lines
    }

    pub(super) fn notices(&self) -> Vec<String> {
        // (see `gone` below for when a job counts as cut off)
        if self.run_dir().join(LOCAL_INPUT).is_file() {
            // The local loop acknowledges these only after the next model call.
            return Vec::new();
        }
        let mut result = Vec::new();
        for path in pending(self.run_dir()) {
            if let Ok(text) = fs::read_to_string(&path)
                && fs::rename(&path, path.with_extension("sent")).is_ok()
            {
                result.push(format!("Owner correction (applies now): {text}\n{RULES_FIRST}"));
            }
        }
        for job in self.jobs(true) {
            result.push(format!("Background job {job}"));
        }
        result
    }
}

/// The list a model gets by default: every running job, then the newest of the others, then how many it leaves out.
/// A long chat has hundreds of finished jobs; all of them in one answer cost the model its attention for nothing
/// (owner, 31 Dec 2026: one answer held about 150). `jobs` is what `AssCodeTools::jobs` gives: "id: state — label".
pub(crate) fn short_list(jobs: Vec<String>, keep: usize) -> String {
    let state = |job: &str| job.split_once(": ").map_or(String::new(), |(_, rest)| rest.to_owned());
    let (running, mut rest): (Vec<String>, Vec<String>) =
        jobs.into_iter().partition(|job| state(job).starts_with("running"));
    // Ids grow with time: the longest, then the greatest, is the newest.
    rest.sort_by_key(|job| {
        let id = job.split(':').next().unwrap_or_default().to_owned();
        std::cmp::Reverse((id.len(), id))
    });
    let older = rest.split_off(keep.min(rest.len()));
    let mut lines = running;
    lines.extend(rest);
    if !older.is_empty() {
        let waiting = older.iter().filter(|job| state(job).contains("collect with bash_job")).count();
        lines.push(format!(
            "({} older jobs not shown{}; bash_job with action list and all: true shows every one)",
            older.len(),
            if waiting == 0 {
                String::new()
            } else {
                format!(", {waiting} of them finished with a result nobody collected")
            }
        ));
    }
    lines.join("\n")
}

/// One line for a failed sandbox command whose error is the sandbox itself and not the work: the package manager has
/// nothing to read there, and there is no home folder. The owner's notes and rules say "check with pacman -Q" and name
/// files as ~/...; bash runs in the sandbox unless told otherwise, so these two came back in chat after chat (the
/// package manager's alone in 9 turns of December 2026). `output` is what the command printed.
pub(crate) fn sandbox_note(command: &str, output: &str) -> String {
    let packages = ["/etc/pacman.conf could not be read", "/etc/makepkg.conf not found", "could not open database"];
    if packages.iter().any(|line| output.contains(line)) {
        return "\n[AssCode] The sandbox has no package database and no /etc/pacman.conf or /etc/makepkg.conf. Ask what \
                is installed (pacman -Q, -Qo, -Ql) with desktop: true; build packages with a makepkg --config file of \
                the project."
            .into();
    }
    let home = command.contains("~/") || command.contains("$HOME") || command.contains("${HOME}");
    if home && (output.contains("No such file or directory") || output.contains("cannot access")) {
        return "\n[AssCode] The sandbox has no home folder: there ~ and $HOME are /tmp. Name the owner's files by their \
                full path (/home/NAME/...), which is the same in the sandbox and on the desktop."
            .into();
    }
    String::new()
}

/// One line for a failed sandbox command that names a file under /tmp which is on the desktop: the sandbox has a
/// /tmp of its own. Empty when the command names no such file. `on_desktop` says whether a path exists there.
pub(crate) fn desktop_tmp_note(command: &str, on_desktop: impl Fn(&Path) -> bool) -> String {
    let mut found: Vec<&str> = Vec::new();
    let mut from = 0;
    while let Some(at) = command[from..].find("/tmp/").map(|at| at + from) {
        let before = command[..at].chars().next_back();
        let end = command[at..]
            .find(|c: char| c.is_whitespace() || "'\"`;|&()<>$*?{}[],".contains(c))
            .map_or(command.len(), |end| at + end);
        from = end.max(at + 5);
        // "/tmp/" in the middle of another path (/ram/tmp/x, $W/tmp/x) is not the folder /tmp.
        if before.is_some_and(|c| c.is_alphanumeric() || "/._-}".contains(c)) {
            continue;
        }
        let path = command[at..end].trim_end_matches(['.', ':', '/']);
        if path.len() > 5 && !found.contains(&path) && on_desktop(Path::new(path)) {
            found.push(path);
        }
        if found.len() == 3 {
            break;
        }
    }
    if found.is_empty() {
        return String::new();
    }
    format!(
        "\n[AssCode] {} {} on the desktop, not in the sandbox: the sandbox has a /tmp of its own, empty at every call. \
         Put files both sides need in /scratch (on the desktop: the folder $ASSCODE_SCRATCH_HOST names); /ram also \
         stays from one sandbox call to the next (on the desktop: $ASSCODE_RAM_HOST).",
        found.join(", "),
        if found.len() == 1 { "is" } else { "are" }
    )
}

/// A background job that will never report: no result, no runner, and not started a moment ago (between the start of
/// a runner and the file with its number, and until it carries its own name, a new job looks the same).
pub(crate) fn gone(job: &Path) -> bool {
    let old = fs::metadata(job.join("spec.json"))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age > std::time::Duration::from_secs(30));
    old && !job.join("done.json").exists() && background::runner(job).is_none()
}

#[cfg(test)]
mod gone_tests {
    use super::gone;
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    #[test]
    fn a_job_cut_off_by_a_restart_is_told_and_a_new_or_finished_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let job = tmp.path();
        let spec = job.join("spec.json");
        fs::write(&spec, "{}").unwrap();
        fs::write(job.join("runner.pid"), "999999999").unwrap();
        assert!(!gone(job), "started a moment ago: its runner may not be there yet");
        fs::File::options()
            .write(true)
            .open(&spec)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        assert!(gone(job), "an hour old, no result, no such process");
        fs::write(job.join("done.json"), "{}").unwrap();
        assert!(!gone(job), "it has a result");
    }
}

#[cfg(test)]
mod friction_tests {
    use super::{desktop_tmp_note, sandbox_note, short_list};
    use std::path::Path;

    fn jobs() -> Vec<String> {
        // As `jobs` gives them: not collected first, then the collected ones, each newest first.
        let mut all = vec!["b9000000000000000300: running — [desktop] a long run".to_owned()];
        all.extend(
            (0..40).rev().map(|n| format!("b90000000000000001{n:02}: finished: exit 0, collect with bash_job — x")),
        );
        all.extend(
            (0..110).rev().map(|n| format!("b9000000000000000{n:03}: finished: exit 0, collected — running: no")),
        );
        all.insert(20, "b9000000000000000299: running — [RAM: build] make".to_owned());
        all
    }

    #[test]
    fn the_list_is_short_and_says_what_it_leaves_out() {
        let text = short_list(jobs(), 10);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 13, "two running, ten others, one line for the rest:\n{text}");
        assert!(lines[0].contains(": running") && lines[1].contains(": running"), "running jobs come first");
        assert!(lines[2].starts_with("b9000000000000000139:"), "then the newest of the others: {}", lines[2]);
        assert!(lines[11].starts_with("b9000000000000000130:"));
        assert_eq!(
            lines[12],
            "(140 older jobs not shown, 30 of them finished with a result nobody collected; bash_job with action list \
             and all: true shows every one)"
        );
        assert!(
            !text.contains("0000000000000000050:"),
            "a collected job whose label says running is not a running job"
        );
    }

    #[test]
    fn a_short_list_is_not_cut_and_says_nothing_more() {
        let few: Vec<String> = jobs().into_iter().take(5).collect();
        let text = short_list(few.clone(), 10);
        assert_eq!(text.lines().count(), 5);
        assert!(!text.contains("not shown"));
        for job in few {
            assert!(text.contains(&job));
        }
    }

    #[test]
    fn a_file_of_the_desktop_under_tmp_is_named_and_nothing_else() {
        let there = |path: &Path| matches!(path.to_str(), Some("/tmp/work/one/oracle.json" | "/tmp/b.txt" | "/tmp/x"));
        let note = desktop_tmp_note("cd /repo && python3 - <<E\nopen('/tmp/work/one/oracle.json')\nE", there);
        assert!(
            note.starts_with("\n[AssCode] /tmp/work/one/oracle.json is on the desktop, not in the sandbox"),
            "{note}"
        );
        assert!(note.contains("/scratch") && note.contains("$ASSCODE_SCRATCH_HOST"));
        let two = desktop_tmp_note("cat /tmp/b.txt; cat \"/tmp/work/one/oracle.json\"; cat /tmp/b.txt.", there);
        assert!(two.contains("/tmp/b.txt, /tmp/work/one/oracle.json are on the desktop"), "{two}");
        for quiet in ["cat /tmp/not-there", "ls /ram/tmp/x", "ls $W/tmp/x", "ls /tmp/", "ls /tmp", "echo hi"] {
            assert_eq!(desktop_tmp_note(quiet, there), "", "{quiet}");
        }
    }

    #[test]
    fn what_only_the_sandbox_lacks_is_said_once_and_only_then() {
        let pacman =
            sandbox_note("pacman -Q mesa", "error: config file /etc/pacman.conf could not be read: No such file");
        assert!(pacman.contains("desktop: true") && pacman.contains("pacman -Q"), "{pacman}");
        assert!(sandbox_note("makepkg -f", "==> ERROR: /etc/makepkg.conf not found.").contains("makepkg --config"));
        let home = sandbox_note("cat ~/.config/x/y", "cat: /tmp/.config/x/y: No such file or directory");
        assert!(home.contains("no home folder") && home.contains("/home/NAME/"), "{home}");
        assert!(
            sandbox_note("cd $HOME/Documents/p", "bash: cd: /tmp/Documents/p: No such file or directory").contains("~")
        );
        for (command, output) in
            [("cat ~/x && false", "exit 1"), ("cargo test", "error[E0308]"), ("ls /nope", "No such file or directory")]
        {
            assert_eq!(sandbox_note(command, output), "", "{command}");
        }
    }
}
