//! A folder on a drive for what must outlive a restart: `/scratch` in every sandbox, when the owner has named a scratch
//! folder in Settings.
//!
//! The owner's rule of 28 Dec 2026: results (finished packages, logs) and whole builds that stay under 1 GiB may go on
//! the drive; big build trees stay in RAM. The rewritable area (`runs/` and `logs/` of the scratch folder) holds
//! 50 GiB, oldest out first. A folder with a file named `KEEP` in it is the owner's to keep: it is never removed and
//! does not count, so kept evidence can grow as far as the drive allows.
//!
//! AssCode sweeps and measures itself. Before, a script did the sweeping "when an agent remembered to run it", and
//! the folder stood at 66 GiB against a budget of 20.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The rewritable area.
pub const BUDGET: u64 = 50 << 30;
/// What one chat or job may hold there before it is told to build in RAM.
pub const BUILD_LIMIT: u64 = 1 << 30;
/// The sweep walks folders: not before every command.
const SWEEP_EVERY: Duration = Duration::from_secs(600);
const AREAS: [&str; 2] = ["logs", "runs"];

/// This chat's or job's folder under the owner's scratch folder (made on first use). None when no scratch folder is
/// set, or it is not a real folder of the owner's on a drive.
pub fn dir(root: Option<&Path>, scope: &str) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let root = root.filter(|root| root.is_absolute())?;
    let meta = fs::symlink_metadata(root).ok()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return None;
    }
    let name: String = scope
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(80)
        .collect();
    if name.is_empty() {
        return None;
    }
    let runs = root.join("runs");
    let dir = runs.join(format!("asscode-{name}"));
    fs::create_dir_all(&dir).ok()?;
    // Really there, and not a link that leads somewhere else.
    (fs::symlink_metadata(&runs).ok()?.is_dir() && fs::symlink_metadata(&dir).ok()?.is_dir()).then_some(dir)
}

/// Bytes on the drive and the newest write under `path`. Links are counted as links, never followed.
pub fn size(path: &Path) -> (u64, SystemTime) {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::symlink_metadata(path) else { return (0, UNIX_EPOCH) };
    let own = (meta.blocks() * 512, meta.modified().unwrap_or(UNIX_EPOCH));
    if !meta.is_dir() {
        return own;
    }
    let (mut total, mut newest) = (0, UNIX_EPOCH);
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        let (bytes, at) = size(&entry.path());
        total += bytes;
        newest = newest.max(at);
    }
    // An empty folder is as old as itself.
    (total, if newest == UNIX_EPOCH { own.1 } else { newest })
}

/// Keep the rewritable area under `budget`: the oldest entries of `runs/` and `logs/` go first. Entries with a KEEP
/// file, and `own` (the folder of the caller, in use), stay. Every removal is written to `retention.log`. Returns
/// what was removed (name, bytes).
pub fn sweep(root: &Path, own: Option<&Path>, budget: u64) -> Vec<(String, u64)> {
    let mut entries = Vec::new();
    for area in AREAS {
        for entry in fs::read_dir(root.join(area)).into_iter().flatten().flatten() {
            let path = entry.path();
            // Kept by the owner: not walked, not counted, not touched.
            if path.join("KEEP").exists() {
                continue;
            }
            let (bytes, newest) = size(&path);
            entries.push((newest, bytes, path));
        }
    }
    let mut used: u64 = entries.iter().map(|entry| entry.1).sum();
    entries.sort();
    let mut removed = Vec::new();
    for (newest, bytes, path) in entries {
        if used <= budget {
            break;
        }
        if Some(path.as_path()) == own {
            continue;
        }
        let gone = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(error) => Err(error),
        };
        if gone.is_err() {
            continue;
        }
        used -= bytes;
        let name = path.strip_prefix(root).unwrap_or(&path).display().to_string();
        if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(root.join("retention.log")) {
            let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
            let _ = writeln!(
                log,
                "{} DELETE {name} {bytes} bytes, last write {} (AssCode, first in first out over {} GiB)",
                secs(SystemTime::now()),
                secs(newest),
                budget >> 30
            );
        }
        removed.push((name, bytes));
    }
    removed
}

/// The sweep, at most every ten minutes for the whole computer.
pub fn sweep_now_and_then(root: &Path, own: Option<&Path>) {
    let stamp = root.join(".asscode-swept");
    let recent = fs::metadata(&stamp)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < SWEEP_EVERY);
    if !recent && fs::write(&stamp, []).is_ok() {
        sweep(root, own, BUDGET);
    }
}

/// What the model is told when its folder on the drive has grown past the rule, or nothing.
pub fn note(dir: &Path, before: u64) -> String {
    said(dir, before, BUILD_LIMIT)
}

fn said(dir: &Path, before: u64, limit: u64) -> String {
    if dir.join("KEEP").exists() {
        return String::new();
    }
    let (now, _) = size(dir);
    if now <= limit || now <= before {
        return String::new();
    }
    format!(
        "[AssCode] /scratch now holds {} MiB (it held {} before this command). The owner's rule: the drive is for \
         results and for builds that stay under {} MiB; a bigger build tree belongs in /ram, with only its result \
         copied to /scratch. Move it there and remove the tree from /scratch. Oldest folders are removed by themselves \
         when the scratch area passes {} GiB; a file named KEEP in a folder keeps it, and that is the owner's call.",
        now >> 20,
        before >> 20,
        limit >> 20,
        BUDGET >> 30
    )
}

#[test]
fn the_scratch_area_is_first_in_first_out_and_kept_folders_do_not_count() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    assert!(dir(None, "chat-1").is_none() && dir(Some(Path::new("relative")), "chat-1").is_none());
    let own = dir(Some(root), "chat/1").unwrap();
    assert_eq!(own, root.join("runs/asscode-chat-1"));
    let make = |name: &str, bytes: usize, age: u64, keep: bool| {
        let folder = root.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("data"), vec![1u8; bytes]).unwrap();
        if keep {
            fs::write(folder.join("KEEP"), "evidence").unwrap();
        }
        let at = SystemTime::now() - Duration::from_secs(age);
        for file in fs::read_dir(&folder).unwrap().flatten() {
            fs::File::options().write(true).open(file.path()).unwrap().set_modified(at).unwrap();
        }
    };
    make("runs/oldest", 300_000, 5000, false);
    make("runs/kept-evidence", 900_000, 9000, true);
    make("runs/newer", 300_000, 100, false);
    make("logs/middle", 300_000, 3000, false);
    make("runs/asscode-chat-1", 300_000, 8000, false);
    make("helpers", 900_000, 9000, false);
    // 1.2 MB rewritable, 700 KB allowed: the two oldest go, but never the caller's own folder, a kept one or helpers.
    let removed = sweep(root, Some(&own), 700_000);
    assert_eq!(removed.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["runs/oldest", "logs/middle"]);
    for stays in ["runs/kept-evidence/data", "runs/newer/data", "runs/asscode-chat-1/data", "helpers/data"] {
        assert!(root.join(stays).exists(), "{stays}");
    }
    let log = fs::read_to_string(root.join("retention.log")).unwrap();
    assert!(log.contains("DELETE runs/oldest") && log.contains("DELETE logs/middle") && log.lines().count() == 2);
    // Under the budget nothing is touched.
    assert!(sweep(root, Some(&own), 700_000).is_empty());

    // A folder past the build limit is named once it grows; a kept one never.
    assert_eq!(note(&own, 0), "", "300 KB is far under the rule's 1 GiB");
    let limit = 2 << 20;
    assert_eq!(said(&own, 0, limit), "");
    fs::write(own.join("tree"), vec![1u8; 3 << 20]).unwrap();
    let told = said(&own, 300_000, limit);
    assert!(told.contains("belongs in /ram") && told.contains("under 2 MiB") && told.contains("50 GiB"), "{told}");
    assert_eq!(said(&own, size(&own).0, limit), "", "said when it grows, not with every later command");
    fs::write(own.join("KEEP"), "the owner said so").unwrap();
    assert_eq!(said(&own, 0, limit), "");
}
