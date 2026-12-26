//! Batch exact edits: validate the entire proposal before writing through the normal checkpoint path.
use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchArgs {
    pub action: String,
    #[serde(default)]
    pub edits: Vec<EditArgs>,
    #[schemars(description = "For undo only: the group number returned by apply, in this turn/attempt")]
    pub group: Option<u32>,
    #[schemars(description = "For commit only: the files (or folders) to commit, all in one git repository")]
    pub paths: Option<Vec<String>>,
    #[schemars(description = "For commit only: the commit message")]
    pub message: Option<String>,
}

struct Target {
    before: Option<String>,
    after: String,
}

impl AssCodeTools {
    fn patch_path(&self, name: &str) -> Result<PathBuf> {
        let given = self.relative(name).map_err(anyhow::Error::msg)?;
        // Symbolic links inside the folders are followed, so two spellings of one file are one edit target; the rules
        // apply to the path as given and to where it really is.
        let path = self.strict_view().resolve(&given).map_err(anyhow::Error::msg)?;
        for path in [&given, &path] {
            ensure!(self.state.profile.in_folders(path) && path.file_name().is_some(), "expected a workspace file");
            if let Some(reason) = self.write_refusal(path) {
                anyhow::bail!("{reason}");
            }
            ensure!(!asscode_policy::secrets::is_rules_file(path), "propose rule files separately with edit_file");
        }
        Ok(path)
    }

    fn patch_target(&self, path: &Path) -> Result<Target> {
        let full = self.workspace().join(path);
        let before = if full.try_exists()? {
            let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(full)?;
            let meta = file.metadata()?;
            ensure!(meta.is_file() && meta.len() <= WRITE_LIMIT as u64, "expected a plain file up to 1 MiB");
            let mut text = String::new();
            file.take(WRITE_LIMIT as u64 + 1).read_to_string(&mut text)?;
            ensure!(text.len() <= WRITE_LIMIT, "file exceeds 1 MiB");
            Some(text)
        } else {
            None
        };
        Ok(Target { after: before.clone().unwrap_or_default(), before })
    }

    /// A git commit of exactly the named paths, made by AssCode itself in the repository those paths are in. Models
    /// cannot write .git and the sandbox never does, so this is the one way to commit without a shell on the owner's
    /// desktop. Hooks do not run (they are programs on the owner's machine), nothing is pushed, and a repository that
    /// signs its commits is left to the owner.
    fn commit(&self, paths: &[String], message: &str) -> Result<String> {
        ensure!((1..=200).contains(&paths.len()), "give 1 to 200 paths to commit");
        let message = message.trim();
        ensure!(!message.is_empty() && message.len() <= 8192 && !message.contains('\0'), "give a commit message");
        let ws = self.workspace();
        let mut inside = Vec::new();
        for name in paths {
            let given = self.relative(name).map_err(anyhow::Error::msg)?;
            ensure!(self.state.profile.in_folders(&given), "{name}: not in your folders");
            if let Some(reason) = self.write_refusal(&given) {
                anyhow::bail!("{name}: {reason}");
            }
            inside.push(given);
        }
        // The closest repository above the first path, inside the owner's folders.
        let first = ws.join(&inside[0]);
        let mut repo = None;
        let mut dir = if first.is_dir() { Some(first.as_path()) } else { first.parent() };
        while let Some(candidate) = dir {
            let Ok(relative) = candidate.strip_prefix(ws) else { break };
            if !self.state.profile.in_folders(relative) {
                break;
            }
            if fs::symlink_metadata(candidate.join(".git")).is_ok() {
                repo = Some(candidate.to_path_buf());
                break;
            }
            dir = candidate.parent();
        }
        let repo = repo.context("the first path is not inside a git repository in your folders")?;
        let mut names = Vec::new();
        for (given, name) in inside.iter().zip(paths) {
            let full = ws.join(given);
            let relative = full.strip_prefix(&repo).ok().filter(|inner| !inner.as_os_str().is_empty());
            let relative = relative.with_context(|| format!("{name}: not a path inside {}", repo.display()))?;
            ensure!(
                fs::symlink_metadata(full.join(".git")).is_err(),
                "{name} is a repository of its own (a submodule): commit inside it, not its folder from outside"
            );
            names.push(relative.to_path_buf());
        }
        let git = |args: &[&str], more: &[PathBuf]| -> Result<std::process::Output> {
            let mut command = std::process::Command::new("/usr/bin/git");
            command
                .current_dir(&repo)
                .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "commit.gpgsign=false"])
                .args(args)
                .args(more)
                .env_clear()
                .env("PATH", "/usr/bin")
                .env("LANG", "C.UTF-8")
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(std::process::Stdio::null());
            if let Some(home) = std::env::var_os("HOME") {
                command.env("HOME", home);
            }
            Ok(command.output()?)
        };
        let said = |output: &std::process::Output| {
            format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
                .trim()
                .chars()
                .take(2000)
                .collect::<String>()
        };
        let signs = git(&["config", "--bool", "--get", "commit.gpgsign"], &[])?;
        ensure!(
            String::from_utf8_lossy(&signs.stdout).trim() != "true",
            "this repository signs its commits, which needs the owner's key: commit it on the desktop"
        );
        let added = git(&["add", "-A", "--"], &names)?;
        ensure!(added.status.success(), "git add: {}", said(&added));
        let committed = git(&["commit", "-q", "-m", message, "--only", "--"], &names)?;
        ensure!(committed.status.success(), "nothing was committed: {}", said(&committed));
        let last = git(&["log", "-1", "--format=%h %s"], &[])?;
        Ok(format!(
            "committed {} in {} ({} path(s) named). Not pushed. AssCode's Undo does not cover commits; \
             `git reset --soft HEAD~1` takes this one back.",
            String::from_utf8_lossy(&last.stdout).trim(),
            repo.strip_prefix(ws)
                .ok()
                .filter(|inner| !inner.as_os_str().is_empty())
                .map_or_else(|| repo.display().to_string(), |inner| inner.display().to_string()),
            names.len()
        ))
    }

    pub(super) fn patch(&self, args: &PatchArgs) -> Result<String> {
        let _guard = self.edit_lock()?;
        let undo = &self.state.undo;
        if args.action == "commit" {
            ensure!(args.edits.is_empty() && args.group.is_none(), "commit takes paths and a message");
            return self.commit(args.paths.as_deref().unwrap_or_default(), args.message.as_deref().unwrap_or_default());
        }
        ensure!(args.paths.is_none() && args.message.is_none(), "paths and message belong to action commit");
        if args.action == "undo" {
            ensure!(args.edits.is_empty(), "undo takes only a group");
            let group = args.group.context("give the group number returned by apply")?;
            let ids: Vec<u32> =
                serde_json::from_slice(&fs::read(undo.join(format!("{group}.group"))).context("unknown group")?)?;
            let current = changes::list(undo)?;
            for id in &ids {
                let item = current.iter().find(|c| c.seq == *id).context("missing patch checkpoint")?;
                self.patch_path(&item.path)?;
                ensure!(!undo.join(format!("{id}.undone")).exists(), "patch already undone");
                ensure!(
                    !current.iter().any(|c| c.seq > *id
                        && c.path == item.path
                        && !undo.join(format!("{}.undone", c.seq)).exists()),
                    "a newer edit to {} must be undone first",
                    item.path
                );
            }
            changes::undo_matching(undo, self.workspace(), |seq| ids.contains(&seq))?;
            return Ok(format!("Undid group {group}: {} files", ids.len()));
        }
        ensure!(
            matches!(args.action.as_str(), "preview" | "apply") && args.group.is_none(),
            "use preview, apply or undo"
        );
        ensure!((1..=64).contains(&args.edits.len()), "give 1–64 edits");
        let mut files = BTreeMap::new();
        for edit in &args.edits {
            let relative = self.patch_path(&edit.path)?;
            let path = relative.to_str().context("invalid path")?.to_owned();
            let file = match files.entry(path.clone()) {
                std::collections::btree_map::Entry::Vacant(slot) => slot.insert(self.patch_target(&relative)?),
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            };
            if edit.old_text.is_empty() {
                ensure!(
                    file.before.is_none() && file.after.is_empty(),
                    "{path}: empty old_text is only for a new file"
                );
                file.after.clone_from(&edit.new_text);
            } else {
                let n = file.after.matches(&edit.old_text).count();
                ensure!(
                    n == 1 || (n > 0 && edit.replace_all),
                    "{path}: old_text matched {n} times; give unique context"
                );
                let growth = edit.new_text.len().saturating_sub(edit.old_text.len());
                ensure!(n.saturating_mul(growth) <= WRITE_LIMIT - file.after.len(), "{path} would exceed 1 MiB");
                file.after = file.after.replace(&edit.old_text, &edit.new_text);
            }
            ensure!(file.after.len() <= WRITE_LIMIT, "{path} would exceed 1 MiB");
        }
        files.retain(|_, f| f.before.as_ref() != Some(&f.after));
        ensure!(!files.is_empty(), "no changes");
        let mut preview = String::new();
        for (name, file) in &files {
            for parent in Path::new(name).ancestors().skip(1) {
                ensure!(!files.contains_key(parent.to_str().unwrap_or("")), "file and folder conflict at {name}");
            }
            if preview.len() < 48_000 {
                preview.push_str(&changes::unified_text(name, file.before.as_deref().unwrap_or_default(), &file.after));
            }
        }
        if preview.len() > 48_000 {
            preview.truncate((0..=48_000).rev().find(|n| preview.is_char_boundary(*n)).unwrap_or(0));
            preview.push_str("\n[preview truncated]");
        }
        if args.action == "preview" {
            return Ok(format!("Preview: {} files, nothing written\n{preview}", files.len()));
        }
        let mut ids = Vec::new();
        let apply = (|| -> Result<()> {
            for (name, file) in files {
                let saved = self
                    .store_checked_up_to(
                        &name,
                        |bytes| {
                            if bytes != file.before.as_deref().map(str::as_bytes) {
                                return Err(format!("{name} changed during the patch"));
                            }
                            Ok(file.after.into_bytes())
                        },
                        WRITE_LIMIT,
                    )
                    .map_err(anyhow::Error::msg)?;
                let Stored::Written { seq, .. } = saved else { anyhow::bail!("unexpected rule proposal") };
                ids.push(seq);
            }
            fs::write(undo.join(format!("{}.group", ids[0])), serde_json::to_vec(&ids)?)?;
            Ok(())
        })();
        if let Err(error) = apply {
            if !ids.is_empty() {
                changes::undo_matching(undo, self.workspace(), |seq| ids.contains(&seq))
                    .with_context(|| format!("{error}; rollback incomplete, inspect file changes"))?;
            }
            return Err(error);
        }
        Ok(format!("Applied group {}: {} files\n{preview}", ids[0], ids.len()))
    }
}
