//! The file tools: read, list, write, edit, patch and look at a picture, and the checks every path goes through.
use super::*;

/// view_image: images larger than this (pixels on the long side, or bytes) are scaled down before they are returned.
const IMAGE_MAX_SIDE: u32 = 1568;

const IMAGE_MAX_BYTES: usize = 3 * 1024 * 1024;

/// Files larger than this are not decoded at all.
const IMAGE_FILE_LIMIT: u64 = 64 * 1024 * 1024;

pub(crate) const READ_LIMIT: u64 = 256 * 1024;

pub(crate) const WRITE_LIMIT: usize = 1024 * 1024;

pub(crate) const LIST_LIMIT: usize = 500;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PathArgs {
    #[schemars(description = "Path relative to the workspace root (\"..\" is not allowed)")]
    pub path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReadArgs {
    pub path: String,
    #[schemars(description = "First line to return, starting at 1 (default 1)")]
    pub start_line: Option<usize>,
    #[schemars(description = "Number of lines to return; omit to read to the end or the 256 KiB output limit")]
    pub line_count: Option<usize>,
}

pub(crate) fn read_lines(file: File, args: &ReadArgs) -> Result<String> {
    use std::io::{BufRead, BufReader};
    let start = args.start_line.unwrap_or(1);
    let count = args.line_count.unwrap_or(usize::MAX);
    ensure!(start > 0 && count > 0, "start_line and line_count must be positive");
    let mut reader = BufReader::new(file);
    for _ in 1..start {
        ensure!(reader.skip_until(b'\n')? != 0, "start_line is past the end of the file");
    }
    ensure!(start == 1 || !reader.fill_buf()?.is_empty(), "start_line is past the end of the file");
    let mut bytes = Vec::new();
    let mut limited = reader.take(READ_LIMIT + 1);
    for _ in 0..count {
        if limited.read_until(b'\n', &mut bytes)? == 0 {
            break;
        }
    }
    let truncated = bytes.len() > READ_LIMIT as usize;
    bytes.truncate(READ_LIMIT as usize);
    let valid = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()])?,
        Err(e) => return Err(e.into()),
    };
    let mut text = valid.to_owned();
    if truncated {
        let line = start + valid.bytes().filter(|b| *b == b'\n').count();
        text.push_str(&format!("\n[truncated at 256 KiB; next unread text on line {line}]"));
    }
    Ok(text)
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct WriteArgs {
    #[schemars(description = "Path relative to the workspace root (\"..\" is not allowed)")]
    pub path: String,
    #[schemars(description = "Complete new file contents (UTF-8, at most 1 MiB)")]
    pub content: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EditArgs {
    #[schemars(description = "Path relative to the workspace root (\"..\" is not allowed)")]
    pub path: String,
    #[schemars(description = "Exact text to replace, copied from the file (include enough lines to be unique)")]
    pub old_text: String,
    #[schemars(description = "Replacement text")]
    pub new_text: String,
    #[schemars(description = "Replace every occurrence instead of requiring exactly one")]
    #[serde(default)]
    pub replace_all: bool,
}

/// What a checked write did: written (with its undo checkpoint), or, for a rule file, proposed to the owner.
pub(crate) enum Stored {
    Written { path: String, bytes: usize, seq: u32 },
    Proposed { path: String, id: String },
}

/// What a model is told when its change to a rule file became a proposal.
fn proposed_note(path: &str, id: &str) -> String {
    format!(
        "not written yet: {path} is one of the owner's rule files, so the change was sent to the owner for approval \
         (request {id}). It takes effect only if they allow it on AssCode's Approvals page. Do not try another way. In your \
         answer, say that the change waits for the owner's approval on the Approvals page, and include this sentence: \
         \"Rule files only change with your approval, so an agent can never loosen the rules it works under.\""
    )
}

impl AssCodeTools {
    /// A refusal of a path that does not start with one of the owner's folders says so, and names the file that was
    /// probably meant. Until 1.0.50 the same slip came back as three different refusals ("no such file or folder in
    /// the workspace", "not in your folders", "the policy hides this path"), none of which named the cause: 28 of 60
    /// refused pictures and all 17 refused commits in the owner's records of December 2026.
    pub(crate) fn with_folder_hint(&self, given: &str, reason: String) -> String {
        match self.folder_hint(given) {
            Some(hint) if !reason.contains("[AssCode]") => format!("{reason}\n{hint}"),
            _ => reason,
        }
    }

    fn folder_hint(&self, given: &str) -> Option<String> {
        let profile = &self.state.profile;
        let relative = self.relative(given).ok()?;
        if relative.as_os_str().is_empty() || profile.in_folders(&relative) || profile.leads_to_folder(&relative) {
            return None;
        }
        let (ws, view, roots) = (self.workspace(), self.view(), profile.folder_roots());
        let mut found: Vec<PathBuf> = Vec::new();
        let mut add = |candidate: PathBuf| {
            if found.len() < 3
                && !found.contains(&candidate)
                && !view.hidden(&candidate)
                && ws.join(&candidate).exists()
            {
                found.push(candidate);
            }
        };
        for root in &roots {
            // The path repeats the end of a folder's name (Documents/x for home/you/Documents), is meant from the
            // folder itself, or from a project one level inside it (where a shell's `cd` had been).
            let parts: Vec<Component> = root.components().collect();
            for skip in 1..parts.len() {
                if let Ok(rest) = relative.strip_prefix(parts[skip..].iter().collect::<PathBuf>()) {
                    add(root.join(rest));
                }
            }
            add(root.join(&relative));
            for entry in fs::read_dir(ws.join(root)).into_iter().flatten().flatten().take(400) {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    add(root.join(entry.file_name()).join(&relative));
                }
            }
        }
        let names =
            |paths: &[PathBuf]| paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ");
        Some(format!(
            "[AssCode] {given:?} does not start with one of your folders. {}",
            match found.as_slice() {
                [] => format!(
                    "Every tool path starts with a folder's name (list \".\" to see them), for example {}/….",
                    roots.first().map(|root| root.display().to_string()).unwrap_or_default()
                ),
                [one] => format!("Did you mean {}?", one.display()),
                many => format!("It could be one of: {}.", names(many)),
            }
        ))
    }

    /// Serialize a group with edits and shell copy-back from parallel calls
    /// in this attempt. Keep the lock out of the command's execution time.
    pub(crate) fn edit_lock(&self) -> std::io::Result<File> {
        let guard = File::open(&self.state.audit_path)?;
        guard.lock()?;
        Ok(guard)
    }

    /// The one safe way to change a file: workspace-only, never protected or hidden paths; the checkpoint is saved
    /// first (or nothing is written); atomic replace keeping the file's permissions. How the file is linked does not
    /// matter: a symbolic link that stays inside the folders is followed (the rules are applied to the path as given
    /// and to where it really is), and a file with several hard links has this one name replaced, so its other names,
    /// inside the folders or outside, keep their contents.
    /// `make` gets the current bytes (None if the file does not exist) and returns the new bytes.
    pub(crate) fn store_checked(
        &self,
        path: &str,
        make: impl FnOnce(Option<&[u8]>) -> std::result::Result<Vec<u8>, String>,
    ) -> std::result::Result<Stored, String> {
        let _guard = self.edit_lock().map_err(|error| error.to_string())?;
        self.store_checked_up_to(path, make, WRITE_LIMIT)
    }

    pub(crate) fn store_checked_up_to(
        &self,
        path: &str,
        make: impl FnOnce(Option<&[u8]>) -> std::result::Result<Vec<u8>, String>,
        limit: usize,
    ) -> std::result::Result<Stored, String> {
        let given = self.relative(path)?;
        if given.as_os_str().is_empty() {
            return Err("name a file".into());
        }
        if let Some(refusal) = self.write_refusal(&given) {
            return Err(refusal.into());
        }
        let relative = self.strict_view().resolve(&given)?;
        if let Some(refusal) = self.write_refusal(&relative) {
            return Err(refusal.into());
        }
        let full = self.workspace().join(&relative);
        let parent = full.parent().ok_or("invalid path")?;
        let created_dirs = self.make_parents(&relative)?;
        let undo_dirs = |created: &[String]| {
            for dir in created.iter().rev() {
                let _ = fs::remove_dir(self.workspace().join(dir));
            }
        };
        let real_parent = match parent.canonicalize() {
            Ok(real) => real,
            Err(_) => {
                undo_dirs(&created_dirs);
                return Err("the folder does not exist in the workspace".to_string());
            }
        };
        if !self.state.profile.contains(&real_parent) {
            undo_dirs(&created_dirs);
            return Err("that path leads outside your folders".into());
        }
        let target = real_parent.join(full.file_name().ok_or("invalid path")?);
        let target_relative = target.strip_prefix(self.workspace()).map_err(|_| "invalid path")?.to_path_buf();
        if let Some(refusal) = self.write_refusal(&target_relative) {
            return Err(refusal.into());
        }
        let mut before = None;
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                // Links were followed above, so this one appeared while the path was being checked.
                return Err("that path changed into a symbolic link while it was being checked; try again".into());
            }
            if !meta.is_file() {
                return Err("not a regular file".into());
            }
            let mut bytes = Vec::new();
            File::open(&target)
                .and_then(|mut file| file.read_to_end(&mut bytes))
                .map_err(|error| format!("cannot read the current file to keep an undo copy: {error}"))?;
            before = Some((bytes, meta.mode()));
        }
        let after = make(before.as_ref().map(|(bytes, _)| bytes.as_slice()))?;
        if after.len() > limit {
            return Err(format!("content is larger than {} MiB", limit / (1024 * 1024)));
        }
        // A model never changes the rules it works under on its own: a rule file change waits for the owner. A
        // rule file reached through a link is still a rule file, whichever of its names was used.
        if asscode_policy::secrets::is_rules_file(&target_relative) || asscode_policy::secrets::is_rules_file(&given) {
            if !created_dirs.is_empty() {
                undo_dirs(&created_dirs);
                return Err("the folder for that rule file does not exist yet; rule files can only be proposed in existing folders".into());
            }
            let shown = target_relative.display().to_string();
            let id = rule_changes::propose(
                &self.state.store,
                &target,
                &shown,
                before.as_ref().map(|(bytes, _)| bytes.as_slice()),
                &after,
                &self.state.undo,
                &target_relative,
            )
            .map_err(|error| format!("{error:#}"))?;
            return Ok(Stored::Proposed { path: shown, id });
        }
        // Stage the replacement before recording a checkpoint. A failed staging
        // write (e.g. disk full) must not leave an unundoable phantom edit.
        let mode = before.as_ref().map_or(0o644, |(_, mode)| mode & 0o777);
        let staged = (|| -> std::io::Result<_> {
            let mut tmp = tempfile::Builder::new().prefix(".asscode-write-").tempfile_in(&real_parent)?;
            tmp.write_all(&after)?;
            tmp.as_file().set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
            tmp.as_file().sync_all()?;
            Ok(tmp)
        })()
        .map_err(|error| {
            undo_dirs(&created_dirs);
            error.to_string()
        })?;
        // No replacement without a way back: the checkpoint must be on disk first.
        let recorded = if created_dirs.is_empty() {
            changes::record(
                &self.state.undo,
                &target_relative,
                before.as_ref().map(|(bytes, mode)| (bytes.as_slice(), *mode)),
                &after,
            )
        } else {
            changes::record_in_new_folders(&self.state.undo, &target_relative, &after, &created_dirs)
        };
        let seq = match recorded {
            Ok(seq) => seq,
            Err(error) => {
                drop(staged);
                undo_dirs(&created_dirs);
                return Err(format!("could not save an undo checkpoint, so nothing was written: {error}"));
            }
        };
        if let Err(error) = staged.persist(&target) {
            drop(error.file);
            undo_dirs(&created_dirs);
            fs::write(self.state.undo.join(format!("{seq}.undone")), [])
                .map_err(|e| format!("{}; rollback incomplete: {e}", error.error))?;
            return Err(error.error.to_string());
        }
        Ok(Stored::Written { path: target_relative.display().to_string(), bytes: after.len(), seq })
    }

    /// Remove an empty real folder in the workspace (never a folder root, a protected or hidden path, `.git` or a
    /// symlink). True when it was removed.
    pub(crate) fn remove_empty_dir(&self, path: &str) -> bool {
        let Ok(relative) = self.relative(path) else { return false };
        if relative.as_os_str().is_empty()
            || self.state.profile.folder_roots().contains(&relative)
            || relative.components().any(|part| part.as_os_str() == ".git")
            || self.write_refusal(&relative).is_some()
        {
            return false;
        }
        let full = self.workspace().join(&relative);
        let Some(parent) = full.parent().and_then(|parent| parent.canonicalize().ok()) else { return false };
        if !self.state.profile.contains(&parent) {
            return false;
        }
        let Some(name) = full.file_name() else { return false };
        let target = parent.join(name);
        fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_dir()) && fs::remove_dir(&target).is_ok()
    }

    /// Delete a workspace file with a checkpoint (undo puts it back). Same refusals as writes. Symbolic links on the
    /// way are followed inside the folders; the name itself is what goes, so a file with several hard links only
    /// loses this name and its other names keep their contents.
    pub(crate) fn delete_checked(&self, path: &str) -> std::result::Result<u32, String> {
        let given = self.relative(path)?;
        let name = given.file_name().ok_or("invalid path")?;
        let folder = self.strict_view().resolve(given.parent().unwrap_or(Path::new("")))?;
        let real_parent = self.workspace().join(folder).canonicalize().map_err(|_| "no such folder".to_string())?;
        if !self.state.profile.contains(&real_parent) {
            return Err("that path leads outside your folders".into());
        }
        let target = real_parent.join(name);
        let relative = target.strip_prefix(self.workspace()).map_err(|_| "invalid path")?.to_path_buf();
        for path in [&given, &relative] {
            if asscode_policy::secrets::is_rules_file(path) {
                return Err("that is one of the owner's rule files: models cannot delete rules (if it should go, say so in your answer)".into());
            }
            if let Some(refusal) = self.write_refusal(path) {
                return Err(refusal.into());
            }
        }
        let meta = fs::symlink_metadata(&target).map_err(|_| "no such file".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("that is a symbolic link: only files are deleted (with a checkpoint), so the link and what it points to stay".into());
        }
        if !meta.is_file() {
            return Err("only a plain file can be deleted".into());
        }
        let bytes = fs::read(&target).map_err(|error| error.to_string())?;
        let seq = changes::record_delete(&self.state.undo, &relative, (&bytes, meta.mode()))
            .map_err(|error| format!("could not save an undo checkpoint, so nothing was deleted: {error}"))?;
        fs::remove_file(&target).map_err(|error| error.to_string())?;
        Ok(seq)
    }

    /// A workspace-relative path without "..", absolute parts or control characters.
    pub(crate) fn relative(&self, path: &str) -> std::result::Result<PathBuf, String> {
        let candidate = Path::new(path);
        if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
            return Err("invalid path".into());
        }
        let mut relative = PathBuf::new();
        for part in candidate.components() {
            match part {
                Component::Normal(part) => relative.push(part),
                Component::CurDir => {}
                Component::RootDir if candidate.starts_with(self.workspace()) => {
                    return self.relative(
                        candidate.strip_prefix(self.workspace()).unwrap_or(candidate).to_str().unwrap_or(""),
                    );
                }
                _ => {
                    return Err("paths must stay inside the workspace (no \"..\", no absolute paths outside it)".into());
                }
            }
        }
        Ok(relative)
    }

    /// Create the missing folders above a file to be written, one level at a time: never through a symlink, never
    /// a protected path or inside `.git`. Returns the folders made (outermost first) so undo can remove them.
    fn make_parents(&self, relative: &Path) -> std::result::Result<Vec<String>, String> {
        let mut created: Vec<String> = Vec::new();
        let Some(parent) = relative.parent() else { return Ok(created) };
        let mut so_far = PathBuf::new();
        let view = self.view();
        for part in parent.components() {
            so_far.push(part);
            let fail = |message: String, created: &[String]| {
                for dir in created.iter().rev() {
                    let _ = fs::remove_dir(self.workspace().join(dir));
                }
                Err(message)
            };
            if let Some(refusal) = self.write_refusal_in(&so_far, &view) {
                return fail(refusal.into(), &created);
            }
            let full = self.workspace().join(&so_far);
            match fs::symlink_metadata(&full) {
                Ok(meta) if meta.is_dir() => {}
                Ok(meta) if meta.file_type().is_symlink() => {
                    return fail(
                        format!("{} is a symbolic link; refusing to write through it", so_far.display()),
                        &created,
                    );
                }
                Ok(_) => return fail(format!("{} is a file, not a folder", so_far.display()), &created),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if created.len() >= 16 {
                        return fail("refusing to create more than 16 nested folders at once".into(), &created);
                    }
                    if let Err(error) = fs::create_dir(&full) {
                        return fail(format!("could not create the folder {}: {error}", so_far.display()), &created);
                    }
                    created.push(so_far.to_string_lossy().into_owned());
                }
                Err(error) => return fail(error.to_string(), &created),
            }
        }
        Ok(created)
    }

    /// Writes, edits and deletions are also refused anywhere inside a `.git` folder, whatever the policy says: git
    /// runs hooks and config from there on the owner's machine, outside the sandbox.
    pub(crate) fn write_refusal(&self, relative: &Path) -> Option<&'static str> {
        // A write also reads the previous contents for previews and undo. Never checkpoint a withheld file.
        self.write_refusal_in(relative, &self.strict_view())
    }

    fn write_refusal_in(&self, relative: &Path, view: &access::Visibility<'_>) -> Option<&'static str> {
        if relative.components().any(|part| part.as_os_str() == ".git") {
            return Some(
                "AssCode never lets a model change a .git folder (git runs its hooks and config on your machine)",
            );
        }
        if view.hidden(relative) {
            return Some("the policy hides this path or its contents are withheld as a possible secret");
        }
        view.protected(relative).then_some("that path is protected by the operator policy")
    }

    /// Listing follows the current setting. Reading, previewing or checkpointing contents is always stricter.
    pub(crate) fn view(&self) -> access::Visibility<'_> {
        access::Visibility {
            profile: &self.state.profile,
            soft_secrets: asscode_store::settings::load(&self.state.store).soft_secrets,
        }
    }

    pub(crate) fn strict_view(&self) -> access::Visibility<'_> {
        access::Visibility { profile: &self.state.profile, soft_secrets: false }
    }

    pub(crate) fn readable_file(&self, relative: &Path) -> std::result::Result<PathBuf, String> {
        let view = self.view();
        let check = |path: &Path| -> std::result::Result<(), String> {
            if view.hidden(path) {
                return Err("no such file or folder in the workspace".into());
            }
            if view.secret(path) {
                return Err(
                    "possible secret: programs can use this file, but file tools cannot show its contents".into()
                );
            }
            Ok(())
        };
        check(relative)?;
        let real = self.existing(relative)?;
        check(real.strip_prefix(self.workspace()).map_err(|_| "outside workspace")?)?;
        Ok(real)
    }

    /// The real location of an existing path (symbolic links followed), which must still be inside the folders. A link
    /// that leaves them is refused by name, with where it points.
    pub(crate) fn existing(&self, relative: &Path) -> std::result::Result<PathBuf, String> {
        let real = self.workspace().join(self.strict_view().resolve(relative)?);
        if fs::symlink_metadata(&real).is_err() {
            return Err("no such file or folder in the workspace".into());
        }
        let profile = &self.state.profile;
        let on_the_way = real.strip_prefix(self.workspace()).is_ok_and(|inner| profile.leads_to_folder(inner));
        if !profile.contains(&real) && !on_the_way {
            return Err("that path leads outside your folders".into());
        }
        Ok(real)
    }
}

#[tool_router(router = files_tools, vis = "pub(crate)")]
impl AssCodeTools {
    #[tool(
        description = "Read a UTF-8 file or range (start_line is 1-based like search_files, line_count optional). Up to 256 KiB per call."
    )]
    pub(crate) fn read_file(&self, Parameters(args): Parameters<ReadArgs>) -> Result<CallToolResult, McpError> {
        let result = (|| -> std::result::Result<String, String> {
            let relative = self.relative(&args.path)?;
            let real = self.readable_file(&relative)?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(&real)
                .map_err(|error| error.to_string())?;
            let meta = file.metadata().map_err(|error| error.to_string())?;
            if !meta.is_file() {
                return Err("not a file".into());
            }
            read_lines(file, &args).map_err(|error| format!("cannot read this UTF-8 range: {error}"))
        })();
        let args = json!({"path": args.path,"start_line":args.start_line,"line_count":args.line_count});
        match result {
            Ok(text) => {
                self.record("read_file", args, "ok", &format!("{} bytes", text.len()));
                ok(text)
            }
            Err(reason) => {
                let reason = self.with_folder_hint(args["path"].as_str().unwrap_or_default(), reason);
                self.record("read_file", args, "refused", &reason);
                refused(reason)
            }
        }
    }

    #[tool(
        description = "List a folder in the workspace (\".\" for the root). Folders end with \"/\"; a symbolic link shows where it points (name -> target)."
    )]
    pub(crate) fn list_dir(&self, Parameters(args): Parameters<PathArgs>) -> Result<CallToolResult, McpError> {
        let result = (|| -> std::result::Result<String, String> {
            let relative = if args.path == "." { PathBuf::new() } else { self.relative(&args.path)? };
            let view = self.view();
            if view.hidden(&relative) {
                return Err("no such file or folder in the workspace".into());
            }
            let real = self.existing(&relative)?;
            // The rules apply to where the folder really is (the same place when no link was followed).
            let inner = real.strip_prefix(self.workspace()).map_err(|_| "outside workspace")?.to_path_buf();
            if view.hidden(&inner) {
                return Err("no such file or folder in the workspace".into());
            }
            let mut names: Vec<String> = fs::read_dir(&real)
                .map_err(|error| error.to_string())?
                .flatten()
                .filter(|entry| !view.hidden(&inner.join(entry.file_name())))
                .map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    match entry.file_type() {
                        Ok(kind) if kind.is_dir() => format!("{name}/"),
                        // A link says where it leads, so nobody takes a linked folder for a file or a link that
                        // leaves the shared folders for a missing one.
                        Ok(kind) if kind.is_symlink() => access::link_note(&view, &entry.path(), &name),
                        _ => name,
                    }
                })
                .collect();
            names.sort();
            let total = names.len();
            names.truncate(LIST_LIMIT);
            let mut text = names.join("\n");
            if total > LIST_LIMIT {
                text.push_str(&format!("\n[{} more entries not shown]", total - LIST_LIMIT));
            }
            Ok(text)
        })();
        let args = json!({"path": args.path});
        match result {
            Ok(text) => {
                self.record("list_dir", args, "ok", &format!("{} entries", text.lines().count()));
                ok(text)
            }
            Err(reason) => {
                let reason = self.with_folder_hint(args["path"].as_str().unwrap_or_default(), reason);
                self.record("list_dir", args, "refused", &reason);
                refused(reason)
            }
        }
    }

    #[tool(
        description = "Create or replace a UTF-8 text file in the workspace. Protected paths are refused. A symbolic link inside the shared folders is followed. Every write can be undone by the owner."
    )]
    pub(crate) fn write_file(&self, Parameters(args): Parameters<WriteArgs>) -> Result<CallToolResult, McpError> {
        if args.content.len() > WRITE_LIMIT {
            return self.finish(
                "write_file",
                json!({"path": args.path, "bytes": args.content.len()}),
                Err("content is larger than 1 MiB".into()),
            );
        }
        let result =
            self.store_checked(&args.path, |_| Ok(args.content.clone().into_bytes())).map(|stored| match stored {
                Stored::Written { path, bytes, seq } => {
                    format!("wrote {bytes} bytes to {path} (checkpoint {seq}, can be undone)")
                }
                Stored::Proposed { path, id } => proposed_note(&path, &id),
            });
        self.finish("write_file", json!({"path": args.path, "bytes": args.content.len()}), result)
    }

    #[tool(
        description = "Edit an existing UTF-8 text file: replace an exact piece of text (old_text) with new_text. old_text must occur exactly once unless replace_all is true. Same protections as write_file; every edit can be undone by the owner."
    )]
    pub(crate) fn edit_file(&self, Parameters(args): Parameters<EditArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"path": args.path, "old_bytes": args.old_text.len(), "new_bytes": args.new_text.len(), "replace_all": args.replace_all});
        if args.old_text.is_empty() {
            return self.finish(
                "edit_file",
                log,
                Err("old_text must not be empty (use write_file to create a file)".into()),
            );
        }
        let mut replaced = 0;
        let result = self
            .store_checked(&args.path, |before| {
                let before = before.ok_or("no such file in the workspace (use write_file to create it)")?;
                let text = std::str::from_utf8(before).map_err(|_| "the file is not UTF-8 text")?;
                let count = text.matches(args.old_text.as_str()).count();
                if count == 0 {
                    return Err("old_text was not found in the file; read it again and copy the text exactly".into());
                }
                if count > 1 && !args.replace_all {
                    return Err(format!("old_text occurs {count} times; add surrounding lines to make it unique, or set replace_all"));
                }
                replaced = count;
                let after = text.replace(args.old_text.as_str(), &args.new_text);
                if after.len() > WRITE_LIMIT {
                    return Err("the edited file would be larger than 1 MiB".into());
                }
                Ok(after.into_bytes())
            })
            .map(|stored| match stored {
                Stored::Written { path, bytes, seq } => {
                    format!("replaced {replaced} occurrence(s) in {path}, now {bytes} bytes (checkpoint {seq}, can be undone)")
                }
                Stored::Proposed { path, id } => proposed_note(&path, &id),
            });
        self.finish("edit_file", log, result)
    }

    #[tool(
        description = "Validate multiple exact edits together. action preview or apply, edits [{path, old_text, new_text, replace_all?}] in order; empty old_text creates a new file. Unified diff; undo with action undo and group in this attempt. Rule files need a separate proposal. action commit with paths and message makes a git commit of exactly those paths in their repository (hooks off, not pushed, not covered by Undo): use it instead of a desktop shell for commits."
    )]
    pub(crate) fn patch_files(
        &self,
        Parameters(args): Parameters<patch::PatchArgs>,
    ) -> Result<CallToolResult, McpError> {
        let log = if args.action == "commit" {
            json!({"action": "commit", "paths": args.paths, "message": args.message})
        } else {
            json!({"action":args.action, "group":args.group, "paths":args.edits.iter().map(|e| &e.path).collect::<Vec<_>>()})
        };
        self.finish("patch_files", log, self.patch(&args).map_err(|e| format!("{e:#}")))
    }

    #[tool(
        description = "Look at an image in the workspace (PNG, JPEG, GIF or WebP): returns the picture itself so you can see it, scaled down if it is very large. Use it to check renders, screenshots, previews and textures."
    )]
    pub(crate) fn view_image(&self, Parameters(args): Parameters<PathArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"path": args.path});
        let result = (|| -> std::result::Result<(String, &'static str, String), String> {
            let relative = self.relative(&args.path)?;
            let real = self.readable_file(&relative)?;
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&real)
                .map_err(|error| error.to_string())?;
            let meta = file.metadata().map_err(|error| error.to_string())?;
            if !meta.is_file() {
                return Err("not a file".into());
            }
            if meta.len() > IMAGE_FILE_LIMIT {
                return Err(format!("the image is larger than {} MiB", IMAGE_FILE_LIMIT / 1024 / 1024));
            }
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            file.read_to_end(&mut bytes).map_err(|error| error.to_string())?;
            // The type comes from the file's own first bytes, never from its name.
            let format = image::guess_format(&bytes).map_err(|_| "not a PNG, JPEG, GIF or WebP image".to_string())?;
            let mime = match format {
                image::ImageFormat::Png => "image/png",
                image::ImageFormat::Jpeg => "image/jpeg",
                image::ImageFormat::Gif => "image/gif",
                image::ImageFormat::WebP => "image/webp",
                _ => return Err("not a PNG, JPEG, GIF or WebP image".into()),
            };
            let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
            let (width, height) =
                reader.into_dimensions().map_err(|error| format!("cannot read the image: {error}"))?;
            if width.max(height) <= IMAGE_MAX_SIDE && bytes.len() <= IMAGE_MAX_BYTES {
                let note = format!("{} ({width}x{height}, {} KB)", relative.display(), bytes.len() / 1024);
                return Ok((base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes), mime, note));
            }
            // Too big to send as it is: decoded (with a memory limit) and scaled down, sent as PNG.
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format);
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(512 * 1024 * 1024);
            reader.limits(limits);
            let decoded = reader.decode().map_err(|error| format!("cannot decode the image: {error}"))?;
            let scaled = decoded.resize(IMAGE_MAX_SIDE, IMAGE_MAX_SIDE, image::imageops::FilterType::Triangle);
            let mut png = Vec::new();
            scaled
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|error| error.to_string())?;
            let note = format!(
                "{} ({width}x{height}, shown scaled to {}x{})",
                relative.display(),
                scaled.width(),
                scaled.height()
            );
            Ok((base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png), "image/png", note))
        })();
        match result {
            Ok((data, mime, note)) => {
                self.record("view_image", log, "ok", &note);
                Ok(CallToolResult::success(vec![ContentBlock::image(data, mime), ContentBlock::text(note)]))
            }
            Err(reason) => {
                let reason = self.with_folder_hint(log["path"].as_str().unwrap_or_default(), reason);
                self.record("view_image", log, "refused", &reason);
                refused(reason)
            }
        }
    }
}
