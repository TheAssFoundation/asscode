//! What a sandboxed command sees and what comes back from it: the owner's folders under an overlay, and the changes
//! in it carried over through the write checks.
use super::*;

const BASH_CHANGE_LIMIT: usize = 500;

/// bash: at most this many hidden paths (each is a whiteout in the sandbox's mask layer).
const MASK_LIMIT: usize = 50_000;

const BASH_FILE_LIMIT: usize = 16 * 1024 * 1024;

/// Symbolic links a bash command made that are looked at after it (those in kept build output stay in the sandbox).
const BASH_LINK_LIMIT: usize = 20_000;

/// One of the owner's folders in a sandbox plan: its place under the common parent, real path, overlay folders.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SandboxFolder {
    root: PathBuf,
    real: PathBuf,
    pub(crate) upper: PathBuf,
    work: PathBuf,
    read_only: bool,
    /// Whiteouts for this folder's hidden paths (see sandbox_plan), if it has any.
    #[serde(default)]
    pub(crate) mask: Option<PathBuf>,
}

/// Everything a sandboxed command needs (see sandbox_plan); a background job keeps it in its spec.json.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SandboxPlan {
    root: PathBuf,
    pub(crate) folders: Vec<SandboxFolder>,
    hidden_dirs: Vec<PathBuf>,
    hidden_files: Vec<PathBuf>,
    read_only: Vec<PathBuf>,
    pub(crate) network: bool,
    gpu: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ram_scope: Option<RamScope>,
    hidden_protected: Vec<String>,
    hidden_secrets: usize,
    /// A network of its own with only loopback (bash's private_net).
    #[serde(default)]
    pub(crate) loopback: bool,
    /// This chat's or job's folder in RAM, shown at /ram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ram_dir: Option<PathBuf>,
    /// This chat's or job's folder on the owner's scratch drive, shown at /scratch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scratch_dir: Option<PathBuf>,
}

/// Where chats and jobs keep build output between calls: RAM, one folder each, never the drive.
fn ram_base() -> PathBuf {
    PathBuf::from(format!("/dev/shm/asscode-{}", unsafe { libc::getuid() }))
}

/// A RAM folder nobody has used for this long is removed (also gone at a reboot).
const RAM_IDLE: Duration = Duration::from_secs(30 * 60);

/// Remove the RAM folders of chats and jobs that have not used theirs for half an hour.
fn sweep_ram(own: Option<&Path>) {
    for entry in fs::read_dir(ram_base()).into_iter().flatten().flatten() {
        let dir = entry.path();
        let used = fs::metadata(dir.join(".used")).or_else(|_| fs::metadata(&dir)).and_then(|meta| meta.modified());
        let idle = used.ok().and_then(|at| at.elapsed().ok()).is_some_and(|idle| idle > RAM_IDLE);
        if idle && Some(dir.as_path()) != own && fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

impl SandboxPlan {
    /// Run a command line in this plan's sandbox (`log_dir` writable at /asscode-log, for background jobs).
    pub fn run(
        &self,
        command: &str,
        timeout: Duration,
        log_dir: Option<&Path>,
    ) -> anyhow::Result<asscode_sandbox::Output> {
        let layers: Vec<asscode_sandbox::Layer<'_>> = self
            .folders
            .iter()
            .map(|folder| asscode_sandbox::Layer {
                lower: &folder.real,
                upper: &folder.upper,
                work: &folder.work,
                at: &folder.root,
                read_only: folder.read_only,
                mask: folder.mask.as_deref(),
            })
            .collect();
        // While the command runs its RAM folder counts as in use (a long background build is not swept away).
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        if let Some(ram) = self.ram_dir.clone() {
            let running = std::sync::Arc::clone(&running);
            std::thread::spawn(move || {
                while running.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = fs::write(ram.join(".used"), []);
                    for _ in 0..600 {
                        if !running.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            });
        }
        let _done = Finally(Some(move || running.store(false, std::sync::atomic::Ordering::Relaxed)));
        // The drive: AssCode itself keeps the scratch area under its budget and says when this folder outgrows the
        // owner's rule for builds on it.
        let scratch = self.scratch_dir.as_deref().filter(|dir| dir.is_dir());
        let held = scratch.map(|dir| {
            if let Some(root) = dir.parent().and_then(Path::parent) {
                scratch::sweep_now_and_then(root, Some(dir));
            }
            scratch::size(dir).0
        });
        let mut output = asscode_sandbox::run_shell(
            &asscode_sandbox::Overlay {
                root: &self.root,
                layers: &layers,
                hidden_dirs: &self.hidden_dirs,
                hidden_files: &self.hidden_files,
                read_only: &self.read_only,
                network: self.network,
                gpu: self.gpu,
                ram_scope: self.ram_scope,
                log_dir,
                loopback: self.loopback,
                ram_dir: self.ram_dir.as_deref().filter(|dir| dir.is_dir()),
                scratch_dir: scratch,
            },
            command,
            timeout,
        )?;
        if let (Some(dir), Some(before)) = (scratch, held) {
            let said = scratch::note(dir, before);
            if !said.is_empty() {
                let line = if output.note.is_empty() { "" } else { "\n" };
                output.note = format!("{}{line}{said}", output.note);
            }
        }
        Ok(output)
    }
}

/// Runs its closure when it goes out of scope.
struct Finally<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for Finally<F> {
    fn drop(&mut self) {
        if let Some(run) = self.0.take() {
            run();
        }
    }
}

/// Unreal build folders, kept in the bash sandbox for an Unreal project without git.
/// Git-ignored files with these endings are things a person reads or runs, not build output: they come back.
const EVIDENCE_ENDINGS: [&str; 22] = [
    "html", "md", "txt", "log", "csv", "json", "png", "jpg", "jpeg", "webp", "gif", "svg", "mp4", "webm", "sh", "py",
    "patch", "diff", "sha256", "pdf", "tsv", "toml",
];

/// More ignored files than this from one command is a build, not evidence.
const EVIDENCE_LIMIT: usize = 60;

/// A folder holding one of these is a build tree (Cargo's target, a CMake or Ninja build folder).
const BUILD_TREE_MARKERS: [&str; 4] = ["CACHEDIR.TAG", "CMakeCache.txt", "build.ninja", ".ninja_log"];

/// A git-ignored change that is evidence: a readable kind of file, not too large, not inside a build tree.
fn is_evidence(folder: &SandboxFolder, change: &OverlayChange) -> bool {
    let Some(source) = &change.source else { return false };
    let path = Path::new(&change.path);
    let readable = path
        .extension()
        .and_then(|ending| ending.to_str())
        .is_some_and(|ending| EVIDENCE_ENDINGS.contains(&ending.to_ascii_lowercase().as_str()));
    if !readable || fs::metadata(source).map_or(true, |meta| meta.len() > BASH_FILE_LIMIT as u64) {
        return false;
    }
    let Ok(inner) = path.strip_prefix(&folder.root) else { return false };
    !inner.ancestors().skip(1).any(|dir| {
        dir.file_name().is_some_and(|name| scan::BUILD_FOLDER_NAMES.iter().any(|build| name == *build))
            || BUILD_TREE_MARKERS.iter().any(|marker| {
                folder.real.join(dir).join(marker).exists() || folder.upper.join(dir).join(marker).exists()
            })
    })
}

const ALWAYS_SANDBOX_ONLY: [&str; 10] = [
    "**/__pycache__/**",
    "**/*.pyc",
    "**/node_modules/**",
    "**/.venv/**",
    "**/venv/**",
    "**/.pytest_cache/**",
    "**/.mypy_cache/**",
    "**/.ruff_cache/**",
    "**/.tox/**",
    "**/.gradle/**",
];

const UNREAL_BUILD_GLOBS: [&str; 6] = [
    "Binaries/**",
    "Intermediate/**",
    "Saved/**",
    "DerivedDataCache/**",
    "Plugins/**/Binaries/**",
    "Plugins/**/Intermediate/**",
];

fn is_unreal_project(ws: &Path) -> bool {
    fs::read_dir(ws)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.path().extension().is_some_and(|ext| ext == "uproject"))
}

/// An overlay whiteout (character device 0/0): over a lower layer, the path it names is not there. Unprivileged
/// processes may create it (Linux 5.8+).
pub(crate) fn whiteout(path: &Path) -> std::io::Result<()> {
    let name =
        std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| std::io::Error::other("bad path"))?;
    if unsafe { libc::mknod(name.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(0, 0)) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// One change the command made, read from the overlay's upper layer.
pub(crate) struct OverlayChange {
    pub(crate) path: String,
    /// The new contents (in the upper layer); None = deleted.
    pub(crate) source: Option<PathBuf>,
    existed: bool,
}

fn is_whiteout(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    meta.file_type().is_char_device() && meta.rdev() == 0
}

fn is_opaque(dir: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return false };
    let mut value = [0u8; 4];
    for name in [c"user.overlay.opaque", c"trusted.overlay.opaque"] {
        let read = unsafe { libc::lgetxattr(path.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        if read > 0 && value[0] == b'y' {
            return true;
        }
    }
    false
}

/// Created, changed and deleted files in the upper layer, compared with the real workspace (`lower`), and the real
/// folders the command deleted (relative paths; they are removed once empty, after their files' deletions apply).
pub(crate) fn overlay_changes(upper: &Path, lower: &Path) -> (Vec<OverlayChange>, Vec<String>) {
    let mut changes = Vec::new();
    let mut gone_dirs = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative_dir) = pending.pop() {
        let dir = upper.join(&relative_dir);
        if !relative_dir.as_os_str().is_empty() && is_opaque(&dir) {
            // The folder was replaced: whatever the real one had and the new one lacks was deleted.
            for inner in walk_dirs(&lower.join(&relative_dir)) {
                let relative = relative_dir.join(&inner);
                if fs::symlink_metadata(upper.join(&relative)).is_err() {
                    gone_dirs.push(relative.display().to_string());
                }
            }
            if let Ok(files) = walk_root(&lower.join(&relative_dir)) {
                for (inner, _) in files {
                    let relative = relative_dir.join(&inner);
                    if fs::symlink_metadata(upper.join(&relative)).is_err() {
                        changes.push(OverlayChange {
                            path: relative.display().to_string(),
                            source: None,
                            existed: true,
                        });
                    }
                }
            }
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let relative = relative_dir.join(entry.file_name());
            let Ok(meta) = entry.metadata() else { continue };
            let real = lower.join(&relative);
            if relative.starts_with(".git") {
                continue;
            }
            if is_whiteout(&meta) {
                match fs::symlink_metadata(&real) {
                    Ok(real_meta) if real_meta.is_dir() => {
                        gone_dirs.push(relative.display().to_string());
                        gone_dirs.extend(
                            walk_dirs(&real).into_iter().map(|inner| relative.join(inner).display().to_string()),
                        );
                        for (inner, _) in walk_root(&real).unwrap_or_default() {
                            changes.push(OverlayChange {
                                path: relative.join(inner).display().to_string(),
                                source: None,
                                existed: true,
                            });
                        }
                    }
                    Ok(_) => changes.push(OverlayChange {
                        path: relative.display().to_string(),
                        source: None,
                        existed: true,
                    }),
                    Err(_) => {}
                }
            } else if meta.is_dir() {
                pending.push(relative);
            } else if meta.is_file() {
                let existed = fs::symlink_metadata(&real).is_ok_and(|real_meta| real_meta.is_file());
                // A copy-up without a content change (chmod, touch) is not a change.
                if existed && fs::read(&real).ok() == fs::read(entry.path()).ok() {
                    continue;
                }
                changes.push(OverlayChange {
                    path: relative.display().to_string(),
                    source: Some(entry.path()),
                    existed,
                });
            }
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    (changes, gone_dirs)
}

/// Every real folder under `root` (relative paths, `root` itself excluded): symlinks are never followed, `.git` is
/// skipped, and the walk is bounded.
fn walk_dirs(root: &Path) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > BIG_WALK_LIMIT {
                return dirs;
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && !kind.is_symlink() && entry.file_name() != ".git" {
                let path = entry.path();
                if let Ok(relative) = path.strip_prefix(root) {
                    dirs.push(relative.display().to_string());
                }
                pending.push(path);
            }
        }
    }
    dirs
}

/// Drop a path from the upper layer so the sandbox shows the real workspace there again.
fn forget(upper: &Path, relative: &str) {
    let path = upper.join(relative);
    if fs::symlink_metadata(&path).is_ok_and(|meta| !meta.is_dir()) {
        let _ = fs::remove_file(&path);
    }
}

/// After applying: remove whiteouts and now-empty folders that would hide the real workspace, and clear the
/// opaque mark of folders whose remaining contents are only kept build output.
fn clean_overlay(
    upper: &Path,
    root: &Path,
    ignored: &std::collections::HashSet<String>,
    keep: &[globset::GlobMatcher],
) {
    let kept = |path: &str| ignored.contains(path) || keep.iter().any(|glob| glob.is_match(path));
    let mut dirs = Vec::new();
    let mut pending = vec![upper.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            let relative = path.strip_prefix(upper).map(|p| root.join(p).display().to_string()).unwrap_or_default();
            if meta.is_dir() {
                dirs.push(path.clone());
                pending.push(path);
            } else if is_whiteout(&meta) && !kept(&relative) {
                let _ = fs::remove_file(&path);
            } else if meta.file_type().is_symlink() && kept(&relative) {
                // A link inside build output that stays in the sandbox stays with it.
            } else if !meta.is_file() {
                let _ = fs::remove_file(&path); // other symlinks and special files never come back
            }
        }
    }
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    for dir in dirs {
        if let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) {
            unsafe {
                libc::lremovexattr(path.as_ptr(), c"user.overlay.opaque".as_ptr());
            }
        }
        let _ = fs::remove_dir(&dir); // only succeeds when empty
    }
}

/// Symlinks and special files under `root`, which bash results never copy back: the relative path, how it is shown
/// (a link with where it points) and whether it was made since `started`. Whiteouts are not special files here.
fn walk_odd(root: &Path, started: SystemTime) -> Vec<(String, String, bool)> {
    let mut odd = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() && !kind.is_symlink() {
                if entry.file_name() != ".git" {
                    pending.push(path);
                }
            } else if !kind.is_file()
                && let Ok(relative) = path.strip_prefix(root)
                && let Ok(meta) = fs::symlink_metadata(&path)
                && !is_whiteout(&meta)
            {
                let relative = relative.display().to_string();
                let shown = match fs::read_link(&path) {
                    Ok(target) => format!("{relative} -> {}", target.display()),
                    Err(_) => relative.clone(),
                };
                odd.push((relative, shown, meta.modified().is_ok_and(|modified| modified >= started)));
            }
            if odd.len() >= BASH_LINK_LIMIT {
                return odd;
            }
        }
    }
    odd
}

/// Remove a job's bash overlay (build output kept between its bash calls). The overlay's work folder can hold
/// entries without permissions, so permissions are restored first. Checkpoints (`undo/`) are kept.
pub fn remove_overlay(job: &Path) {
    let base = job.join("bash-overlay");
    if !base.exists() {
        return;
    }
    let mut pending = vec![base.clone()];
    while let Some(dir) = pending.pop() {
        let _ = fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(entry.path());
            }
        }
    }
    let _ = fs::remove_dir_all(&base);
}

impl AssCodeTools {
    /// Globs whose changes stay in the bash sandbox (build output): the policy's, else Unreal's build folders for a
    /// folder that is an Unreal project without git.
    pub(crate) fn sandbox_only(&self) -> Vec<globset::GlobMatcher> {
        let ws = self.workspace();
        let mut globs = self.state.profile.sandbox_only.clone();
        if globs.is_empty() {
            for root in self.state.profile.folder_roots() {
                let folder = ws.join(&root);
                if !folder.join(".git").exists() && is_unreal_project(&folder) {
                    let prefix =
                        if root.as_os_str().is_empty() { String::new() } else { format!("{}/", root.display()) };
                    globs.extend(UNREAL_BUILD_GLOBS.iter().map(|glob| format!("{prefix}{glob}")));
                }
            }
        }
        // Caches and dependencies never come back into the owner's folders, git or not (Python bytecode from running
        // a test, node_modules, virtualenvs, tool caches); they stay in the sandbox for later calls of the same job.
        globs.extend(ALWAYS_SANDBOX_ONLY.iter().map(|glob| glob.to_string()));
        globs.iter().filter_map(|glob| compile_glob(glob).ok()).collect()
    }

    /// Everything a sandboxed command needs, worked out now (folders and their overlays under `base`, hidden paths, the
    /// owner's GPU and network settings). Serializable, so a background job's detached runner uses exactly this plan.
    pub(crate) fn sandbox_plan(
        &self,
        base: &Path,
        ram_scope: Option<RamScope>,
    ) -> std::result::Result<SandboxPlan, String> {
        let settings = asscode_store::settings::load(&self.state.store);
        if ram_scope == Some(RamScope::Vm) && !settings.kvm {
            return Err("KVM is off. Guest boots need Settings → KVM for sandboxed guest boots. For builds use ram_scope: build.".into());
        }
        let mut plan = self.plan_with_settings(base, &settings)?;
        plan.ram_scope = ram_scope;
        Ok(plan)
    }

    pub(crate) fn plan_with_settings(
        &self,
        base: &Path,
        settings: &asscode_store::settings::Settings,
    ) -> std::result::Result<SandboxPlan, String> {
        let ws = self.workspace().to_path_buf();
        let profile = &self.state.profile;
        // One overlay per folder: build output written by one call is still there for the next. A folder the owner
        // made read-only is mounted read-only instead.
        let several = profile.folders.len() > 1;
        let mut folders = Vec::new();
        for (root, real) in profile.folder_roots().into_iter().zip(profile.folders.iter().cloned()) {
            let folder_base = if several {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                std::hash::Hash::hash(&real, &mut hasher);
                base.join(format!("bash-overlay/{:016x}", std::hash::Hasher::finish(&hasher)))
            } else {
                base.join("bash-overlay")
            };
            let (upper, work) = (folder_base.join("upper"), folder_base.join("work"));
            for dir in [&upper, &work] {
                fs::create_dir_all(dir).map_err(|error| error.to_string())?;
            }
            let read_only = self.strict_view().protected(&root);
            folders.push(SandboxFolder { root, real, upper, work, read_only, mask: None });
        }
        let writable =
            |relative: &Path| folders.iter().any(|folder| !folder.read_only && relative.starts_with(&folder.root));
        // Hidden in the sandbox: protected paths inside writable folders, the policy's hidden list and names that look
        // like secrets. Nothing is hidden for how it is linked: a hard link is a file of the folder like any other.
        let mut hidden_dirs = Vec::new();
        let mut hidden_files = Vec::new();
        let mut hidden_protected = Vec::new();
        for protected in &profile.protected {
            let relative = protected.strip_prefix(&ws).unwrap_or(protected).to_path_buf();
            if !writable(&relative) || folders.iter().any(|folder| folder.root == relative) {
                continue; // a read-only folder is mounted read-only, whole
            }
            if let Ok(meta) = fs::symlink_metadata(ws.join(&relative)) {
                hidden_protected.push(relative.display().to_string());
                if meta.is_dir() { hidden_dirs.push(relative) } else { hidden_files.push(relative) }
            }
        }
        // In the softer mode programs see the real names and can use the files. No whole-tree scan is needed
        // for Bash in that case; explicit policy masks below always apply.
        let view = self.strict_view();
        let mut secret_dirs = Vec::new();
        let mut secret_files = Vec::new();
        if !settings.soft_secrets {
            let scanned = view.scan_folders_with(false, false)?;
            secret_dirs.extend(scanned.secret_dirs.into_iter().filter(|path| view.secret(path)));
            secret_files.extend(scanned.secret_files.into_iter().filter(|path| view.secret(path)));
        }
        for listed in &profile.hidden {
            let relative = listed.strip_prefix(&ws).unwrap_or(listed).to_path_buf();
            if !profile.in_folders(&relative) {
                continue; // outside the folders nothing is mounted anyway
            }
            match fs::symlink_metadata(ws.join(&relative)) {
                Ok(meta) if meta.is_dir() => secret_dirs.push(relative),
                Ok(_) => secret_files.push(relative),
                Err(_) => {}
            }
        }
        if secret_dirs.len() + secret_files.len() > MASK_LIMIT {
            return Err(format!(
                "your folders have more than {MASK_LIMIT} hidden files; choose narrower folders in AssCode's Folders page"
            ));
        }
        let hidden_secrets = secret_dirs.len() + secret_files.len();
        hidden_dirs.extend(secret_dirs);
        hidden_files.extend(secret_files);
        // Every hidden path becomes a whiteout in a mask layer over its folder: in the sandbox it is not there at all
        // (not listed, not openable), instead of an empty stand-in that still shows its name.
        for folder in &mut folders {
            let mask = folder.upper.parent().ok_or("bad overlay folder")?.join("mask");
            if mask.exists() {
                fs::remove_dir_all(&mask).map_err(|error| format!("could not clear the sandbox mask: {error}"))?;
            }
            let mut inside: Vec<PathBuf> = hidden_dirs
                .iter()
                .chain(&hidden_files)
                .filter_map(|path| path.strip_prefix(&folder.root).ok().map(Path::to_path_buf))
                .filter(|inner| !inner.as_os_str().is_empty())
                .collect();
            if inside.is_empty() {
                continue;
            }
            inside.sort();
            inside.dedup();
            fs::create_dir_all(&mask).map_err(|error| error.to_string())?;
            let mut masked: Vec<PathBuf> = Vec::new();
            for inner in inside {
                // A path inside one that is already gone needs nothing more.
                if masked.iter().any(|gone| inner.starts_with(gone)) {
                    continue;
                }
                let target = mask.join(&inner);
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                whiteout(&target)
                    .map_err(|error| format!("could not hide {} in the sandbox: {error}", inner.display()))?;
                masked.push(inner);
            }
            folder.mask = Some(mask);
        }
        let (hidden_dirs, hidden_files): (Vec<PathBuf>, Vec<PathBuf>) = (Vec::new(), Vec::new());
        Ok(SandboxPlan {
            root: ws,
            folders,
            hidden_dirs,
            hidden_files,
            read_only: profile.read_only.clone(),
            network: !self.state.local && settings.network,
            gpu: settings.gpu,
            ram_scope: None,
            hidden_protected,
            hidden_secrets,
            loopback: false,
            ram_dir: self.ram_dir(),
            scratch_dir: scratch::dir(settings.scratch.as_deref(), &self.state.scope),
        })
    }

    /// This chat's or job's folder in RAM (made on first use; None where /dev/shm is not RAM).
    fn ram_dir(&self) -> Option<PathBuf> {
        let name: String = self
            .state
            .scope
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
            .take(80)
            .collect();
        if name.is_empty() {
            return None;
        }
        let base = ram_base();
        let dir = base.join(name);
        let private = |path: &Path| {
            fs::create_dir(path)
                .or_else(|error| if error.kind() == std::io::ErrorKind::AlreadyExists { Ok(()) } else { Err(error) })?;
            fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        };
        private(&base).ok()?;
        private(&dir).ok()?;
        // Ours, a real folder, and really RAM: anything else is not used.
        let meta = fs::symlink_metadata(&dir).ok()?;
        let tmpfs = fs::read_to_string("/proc/mounts").is_ok_and(|mounts| {
            mounts
                .lines()
                .any(|line| line.split(' ').nth(1) == Some("/dev/shm") && line.split(' ').nth(2) == Some("tmpfs"))
        });
        if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } || !tmpfs {
            return None;
        }
        let _ = fs::write(dir.join(".used"), []);
        sweep_ram(Some(&dir));
        Some(dir)
    }

    /// Bring a finished command's changes back into the owner's folders through the write_file checks (each one an
    /// undoable checkpoint; files changed since `started` are left alone). Returns the report's change sections.
    pub(crate) fn apply_plan(&self, plan: &SandboxPlan, started: SystemTime) -> (String, bool) {
        let ws = &plan.root;
        let folders = &plan.folders;
        // Changes per writable folder, as workspace-relative paths (the folder's place in front).
        let mut changes: Vec<(usize, OverlayChange)> = Vec::new();
        let mut gone_dirs: Vec<String> = Vec::new();
        for (index, folder) in folders.iter().enumerate().filter(|(_, folder)| !folder.read_only) {
            let (folder_changes, folder_gone) = overlay_changes(&folder.upper, &folder.real);
            for mut change in folder_changes {
                change.path = folder.root.join(&change.path).display().to_string();
                changes.push((index, change));
            }
            gone_dirs.extend(folder_gone.into_iter().map(|dir| folder.root.join(dir).display().to_string()));
        }
        let sandbox_only = self.sandbox_only();
        let ignored = self.git_ignored(changes.iter().map(|(_, change)| change.path.as_str()));
        let mut applied = Vec::new();
        let mut skipped = Vec::new();
        let mut held_back = 0usize;
        // Git-ignored files a person reads (a review page, a picture, a log, a script) come back like any other
        // change; ignored build output stays in the sandbox. A command that makes more of them than a person reads
        // is producing build output.
        let evidence: std::collections::HashSet<&str> = {
            let found: Vec<&str> = changes
                .iter()
                .filter(|(index, change)| {
                    ignored.contains(&change.path)
                        && !sandbox_only.iter().any(|glob| glob.is_match(&change.path))
                        && is_evidence(&folders[*index], change)
                })
                .map(|(_, change)| change.path.as_str())
                .collect();
            if found.len() <= EVIDENCE_LIMIT { found.into_iter().collect() } else { Default::default() }
        };
        for (index, change) in &changes {
            if (ignored.contains(&change.path) && !evidence.contains(change.path.as_str()))
                || sandbox_only.iter().any(|glob| glob.is_match(&change.path))
            {
                held_back += 1; // stays in the overlay for the rest of the job
                continue;
            }
            let outcome = if applied.len() + skipped.len() >= BASH_CHANGE_LIMIT {
                Err(format!("more than {BASH_CHANGE_LIMIT} changed files in one command"))
            } else if fs::symlink_metadata(ws.join(&change.path))
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| modified > started)
            {
                Err("the workspace copy changed while the command ran".into())
            } else {
                match &change.source {
                    Some(source) => fs::read(source)
                        .map_err(|error| error.to_string())
                        .and_then(|bytes| self.store_checked_up_to(&change.path, |_| Ok(bytes), BASH_FILE_LIMIT))
                        .map(|stored| match stored {
                            Stored::Written { bytes, seq, .. } => {
                                // A script the command made executable (or a file it took that away from) keeps
                                // that: the checked write only carries the contents.
                                if let (Ok(made), Ok(now)) = (fs::metadata(source), fs::metadata(ws.join(&change.path)))
                                    && made.mode() & 0o111 != now.mode() & 0o111
                                {
                                    let mode = (now.mode() & 0o666) | (made.mode() & 0o111);
                                    let _ = fs::set_permissions(
                                        ws.join(&change.path),
                                        std::os::unix::fs::PermissionsExt::from_mode(mode),
                                    );
                                }
                                format!(
                                    "{} {} ({bytes} bytes, checkpoint {seq})",
                                    if change.existed { "M" } else { "A" },
                                    change.path
                                )
                            }
                            Stored::Proposed { id, .. } => format!(
                                "P {} (a rule file: not changed; proposed to the owner for approval as request {id})",
                                change.path
                            ),
                        }),
                    None => {
                        self.delete_checked(&change.path).map(|seq| format!("D {} (checkpoint {seq})", change.path))
                    }
                }
            };
            match outcome {
                Ok(line) => applied.push(line),
                Err(reason) => skipped.push(format!("{}: not applied, {reason}", change.path)),
            }
            // Applied or not, the sandbox goes back to showing the real folder for this path.
            let folder = &folders[*index];
            if let Ok(inner) = Path::new(&change.path).strip_prefix(&folder.root) {
                forget(&folder.upper, &inner.display().to_string());
            }
        }
        // Folders the command deleted go too once their files are gone, deepest first. Only empty real folders are
        // removed, so a folder keeps any file that was held back, refused or added meanwhile; undoing a deleted file
        // recreates its folder.
        gone_dirs.sort_by_key(|dir| std::cmp::Reverse(Path::new(dir).components().count()));
        gone_dirs.dedup();
        for dir in &gone_dirs {
            if self.remove_empty_dir(dir) {
                applied.push(format!("D {dir}/ (empty folder)"));
            }
        }
        // Symbolic links (and other special files) a command made. In build output that stays in the sandbox they stay
        // with it (a virtualenv's python, node_modules/.bin), so later commands of the job find them. Anywhere else
        // they are not put into the owner's folders, and are dropped from the sandbox as well so that it keeps
        // showing the real folder: each of those is named in the report, never dropped without a word.
        let mut links: Vec<(String, String, bool)> = Vec::new();
        for folder in folders.iter().filter(|folder| !folder.read_only) {
            for (inner, shown, fresh) in walk_odd(&folder.upper, started) {
                let path = folder.root.join(inner).display().to_string();
                links.push((path, folder.root.join(shown).display().to_string(), fresh));
            }
        }
        let mut stays = self.git_ignored(links.iter().map(|(path, _, _)| path.as_str()));
        stays.extend(
            links
                .iter()
                .filter(|(path, _, _)| sandbox_only.iter().any(|glob| glob.is_match(path)))
                .map(|(path, _, _)| path.clone()),
        );
        let kept_links = links.iter().filter(|(path, _, fresh)| *fresh && stays.contains(path)).count();
        let odd: Vec<String> =
            links.into_iter().filter(|(path, _, _)| !stays.contains(path)).map(|(_, shown, _)| shown).collect();
        stays.extend(ignored.iter().cloned());
        for folder in folders.iter().filter(|folder| !folder.read_only) {
            clean_overlay(&folder.upper, &folder.root, &stays, &sandbox_only);
        }
        let mut text = if applied.is_empty() {
            "--- workspace changes ---\nnone\n".to_owned()
        } else {
            format!("--- workspace changes applied (each can be undone) ---\n{}\n", applied.join("\n"))
        };
        if !skipped.is_empty() {
            text.push_str(&format!("--- not applied ---\n{}\n", skipped.join("\n")));
        }
        if !plan.hidden_protected.is_empty() {
            text.push_str(&format!(
                "(protected paths are hidden in the sandbox and untouched in the real workspace; git status there shows \
                 them as deleted, which is not a real change: {})\n",
                plan.hidden_protected.join(", ")
            ));
        }
        if plan.hidden_secrets > 0 {
            text.push_str(&format!(
                "({} path(s) masked by the owner's hidden list or secret rules in the sandbox)\n",
                plan.hidden_secrets
            ));
        }
        if held_back > 0 {
            text.push_str(&format!(
                "({held_back} build-output file(s) stayed in the sandbox for later commands in this job)\n"
            ));
        }
        if kept_links > 0 {
            text.push_str(&format!(
                "({kept_links} new symbolic link(s) in build output stayed in the sandbox with it, for later commands in \
                 this job)\n"
            ));
        }
        if !odd.is_empty() {
            let more = odd.len().saturating_sub(20);
            text.push_str(&format!(
                "(NOT KEPT: {} symbolic link(s) or special file(s) this command made: {}{}. New links are never put into \
                 the owner's real folders, and these were removed from the sandbox too, so later commands will not find \
                 them. If a step needs one, make it inside build output that stays in the sandbox (a git-ignored folder, \
                 node_modules, a virtualenv) or copy the file instead; say so rather than reporting the link as made)\n",
                odd.len(),
                odd.iter().take(20).cloned().collect::<Vec<_>>().join(", "),
                if more > 0 { format!(", and {more} more") } else { String::new() }
            ));
        }
        // Do not derive this from command output. A rejected change also makes the tested tree uncertain.
        (text, applied.is_empty() && skipped.is_empty() && odd.is_empty())
    }

    /// Paths the real workspace's git would ignore. Runs against the owner's repository, never the sandbox copy
    /// (a model-controlled .git/config could otherwise run commands on the host).
    pub(crate) fn git_ignored<'a>(&self, paths: impl Iterator<Item = &'a str>) -> std::collections::HashSet<String> {
        let ws = self.workspace();
        let roots = self.state.profile.folder_roots();
        let mut ignored = std::collections::HashSet::new();
        // Each path is answered by the closest repository that holds it inside its folder, as that repository's own
        // `git status` would: the folder itself, or one nested in it (projects/<name>/ when the folder is projects/).
        // Models cannot create .git anywhere (writes refuse that name), so every repository found here is the owner's.
        let mut by_repo: std::collections::BTreeMap<PathBuf, Vec<String>> = Default::default();
        let mut is_repo: std::collections::HashMap<PathBuf, bool> = Default::default();
        for path in paths {
            let path = Path::new(path);
            let Some(root) =
                roots.iter().filter(|root| path.starts_with(root)).max_by_key(|root| root.components().count())
            else {
                continue;
            };
            let mut dir = path.parent();
            while let Some(candidate) = dir.filter(|candidate| candidate.starts_with(root)) {
                let repo = *is_repo.entry(candidate.to_path_buf()).or_insert_with(|| {
                    fs::symlink_metadata(ws.join(candidate).join(".git")).is_ok()
                        && ws.join(candidate).canonicalize().is_ok_and(|real| self.state.profile.contains(&real))
                });
                if repo {
                    if let Ok(inner) = path.strip_prefix(candidate) {
                        by_repo.entry(candidate.to_path_buf()).or_default().push(inner.display().to_string());
                    }
                    break;
                }
                dir = candidate.parent();
            }
        }
        for (repo, inner) in by_repo {
            let folder = ws.join(&repo);
            let input: String = inner.iter().map(|path| format!("{path}\0")).collect();
            let child = std::process::Command::new("/usr/bin/git")
                .arg("-C")
                .arg(&folder)
                .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "check-ignore", "--stdin", "-z"])
                .env_clear()
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", "/nonexistent")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn();
            let Ok(mut child) = child else { continue };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(input.as_bytes());
            }
            let Ok(output) = child.wait_with_output() else { continue };
            for path in String::from_utf8_lossy(&output.stdout).split('\0').filter(|path| !path.is_empty()) {
                ignored.insert(repo.join(path).display().to_string());
            }
        }
        ignored
    }
}
