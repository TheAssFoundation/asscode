//! Old compiler build folders: what `cargo` made and can make again. Found by cargo's own marks, never by name alone.
//! `asscode build-tidy` lists or deletes them; packaging/asscode-build-tidy.timer runs it once a day when switched on.
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, serde::Serialize)]
pub struct Found {
    pub path: PathBuf,
    pub bytes: u64,
    /// Days since anything in it was written
    pub days: u64,
    /// Why it stays; nothing when it can go
    pub kept: Option<&'static str>,
}
/// How many days a build folder must lie untouched: two weeks, or three days on a drive with less than 15 % free.
pub fn days(free: u64, total: u64) -> u64 {
    if u128::from(free) * 100 < u128::from(total) * 15 { 3 } else { 14 }
}
/// Free and total bytes of the drive that holds `path`
pub fn room(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `name` is a C string, and `stat` is read only after the call filled it.
    let stat = unsafe {
        if libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("no room figure for {}", path.display()));
        }
        stat.assume_init()
    };
    Ok((stat.f_bavail * stat.f_frsize, stat.f_blocks * stat.f_frsize))
}
fn folders(path: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    // file_type does not follow links
    entries.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}
/// Cargo writes .rustc_info.json into every build folder, and most have its CACHEDIR.TAG or lie in a project as `target`.
fn made_by_cargo(path: &Path) -> bool {
    path.join(".rustc_info.json").is_file()
        && (fs::read_to_string(path.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.contains("created by cargo"))
            || path.ends_with("target")
                && path.join("debug").is_dir() | path.join("release").is_dir()
                && path.with_file_name("Cargo.toml").is_file())
}
fn find(path: &Path, found: &mut Vec<PathBuf>) {
    for folder in folders(path) {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        if made_by_cargo(&folder) {
            found.push(folder);
        } else if !name.starts_with('.') && name != "node_modules" {
            find(&folder, found);
        }
    }
}
/// Bytes and the last write of everything in a folder; None when a part of it cannot be read
fn measure(path: &Path) -> Option<(u64, SystemTime)> {
    use std::os::unix::fs::MetadataExt;
    let own = fs::symlink_metadata(path).ok()?;
    let mut all = (own.blocks() * 512, own.modified().ok()?);
    if own.is_dir() {
        for entry in fs::read_dir(path).ok()? {
            let (bytes, time) = measure(&entry.ok()?.path())?;
            all = (all.0 + bytes, all.1.max(time));
        }
    }
    Some(all)
}
/// Programs that run now: their files and the folders they work in
fn running() -> HashSet<PathBuf> {
    let processes = folders(Path::new("/proc"));
    processes.iter().flat_map(|p| [p.join("exe"), p.join("cwd")]).filter_map(|link| fs::read_link(link).ok()).collect()
}
/// Where the user's commands, menu entries and services point to
fn started(home: &Path) -> (Vec<PathBuf>, String) {
    let files = |folder: &str| fs::read_dir(home.join(folder)).into_iter().flatten().flatten().map(|e| e.path());
    let links = files(".local/bin").filter_map(|path| fs::canonicalize(path).ok()).collect();
    let text = [".local/bin", ".local/share/applications", ".config/autostart", ".config/systemd/user"]
        .into_iter()
        .flat_map(files)
        .filter(|path| fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() < 1 << 20))
        .filter_map(|path| fs::read_to_string(path).ok())
        .collect::<Vec<_>>()
        .join("\n")
        .replace("%h", &home.to_string_lossy())
        .replace("$HOME", &home.to_string_lossy());
    (links, text)
}
/// Cargo holds a lock in the folder of each profile while it builds.
fn building(path: &Path) -> bool {
    folders(path)
        .into_iter()
        .flat_map(|profile| [profile.clone()].into_iter().chain(folders(&profile)))
        .filter_map(|profile| fs::File::open(profile.join(".cargo-lock")).ok())
        .any(|lock| lock.try_lock().is_err())
}
/// True also when git cannot say
fn in_git(path: &Path) -> bool {
    let Some(project) = path.parent() else { return true };
    if !project.ancestors().any(|folder| folder.join(".git").exists()) {
        return false;
    }
    let listed = std::process::Command::new("git").args(["ls-files", "--"]).arg(path).current_dir(project).output();
    !listed.is_ok_and(|out| out.status.success() && out.stdout.is_empty())
}
/// Every build folder below `roots`. One can go when nothing in it was written for `days` days and nothing uses it.
pub fn scan(roots: &[PathBuf], home: &Path, now: SystemTime, days: impl Fn(&Path) -> u64) -> Vec<Found> {
    let mut paths = Vec::new();
    for root in roots.iter().filter_map(|root| fs::canonicalize(root).ok()) {
        find(&root, &mut paths);
    }
    paths.sort();
    paths.dedup();
    let (running, (links, text)) = (running(), started(home));
    let linked =
        |path: &Path| links.iter().any(|used| used.starts_with(path)) || text.contains(&*path.to_string_lossy());
    paths
        .into_iter()
        .map(|path| {
            let measured = measure(&path);
            let age =
                measured.and_then(|(_, last)| now.duration_since(last).ok()).map_or(0, |age| age.as_secs() / 86400);
            let kept = match () {
                () if measured.is_none() => Some("cannot be read"),
                () if age < days(&path) => Some("used lately"),
                () if running.iter().any(|used| used.starts_with(&path)) => Some("running"),
                () if building(&path) => Some("being built"),
                () if linked(&path) => Some("a program is started from it"),
                () if in_git(&path) => Some("has files kept in git"),
                () => None,
            };
            Found { bytes: measured.map_or(0, |(bytes, _)| bytes), days: age, kept, path }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const DAY: Duration = Duration::from_secs(86400);

    /// A project with a build folder
    fn project(home: &Path, name: &str) -> PathBuf {
        let target = home.join("work").join(name).join("target");
        fs::create_dir_all(target.join("debug/deps")).unwrap();
        fs::write(target.join("../Cargo.toml"), "").unwrap();
        fs::write(target.join("../main.rs"), "source").unwrap();
        fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        fs::write(target.join("debug/deps/a.o"), vec![1; 100_000]).unwrap();
        fs::write(target.join("debug/.cargo-lock"), "").unwrap();
        target.canonicalize().unwrap()
    }
    fn look(home: &Path, after: u32) -> Vec<Found> {
        scan(&[home.join("work")], home, SystemTime::now() + DAY * after, |_| 14)
    }

    #[test]
    fn old_build_folders_go_and_young_ones_stay() {
        let home = tempfile::tempdir().unwrap();
        let target = project(home.path(), "a");
        let found = look(home.path(), 20);
        assert_eq!((found.len(), &found[0].path, found[0].days, found[0].kept), (1, &target, 20, None));
        assert!(found[0].bytes >= 100_000);
        assert_eq!(look(home.path(), 13)[0].kept, Some("used lately"));
    }
    #[test]
    fn only_what_cargo_marked_is_found() {
        let home = tempfile::tempdir().unwrap();
        let work = home.path().join("work");
        fs::create_dir_all(work.join("archery/target")).unwrap();
        fs::write(work.join("archery/target/scores.txt"), "mine").unwrap();
        fs::write(work.join("archery/Cargo.toml"), "").unwrap();
        // the mark alone, without cargo's tag or a project beside it
        fs::create_dir_all(work.join("odd/target")).unwrap();
        fs::write(work.join("odd/target/.rustc_info.json"), "").unwrap();
        // a link to a build folder elsewhere is not followed
        let other = tempfile::tempdir().unwrap();
        let target = project(other.path(), "x");
        std::os::unix::fs::symlink(target, work.join("link")).unwrap();
        assert!(look(home.path(), 20).is_empty());
    }
    #[test]
    fn what_is_in_use_stays() {
        let home = tempfile::tempdir().unwrap();
        let linked = project(home.path(), "linked");
        fs::create_dir_all(home.path().join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(linked.join("debug/deps/a.o"), home.path().join(".local/bin/a")).unwrap();
        let started = project(home.path(), "started");
        fs::create_dir_all(home.path().join(".local/share/applications")).unwrap();
        fs::write(
            home.path().join(".local/share/applications/b.desktop"),
            format!("Exec={}/debug/b\n", started.display()),
        )
        .unwrap();
        let locked = project(home.path(), "locked");
        let lock = fs::File::open(locked.join("debug/.cargo-lock")).unwrap();
        lock.lock().unwrap();
        let running = project(home.path(), "running");
        fs::copy("/usr/bin/sleep", running.join("debug/run")).unwrap();
        let mut program = std::process::Command::new(running.join("debug/run")).arg("30").spawn().unwrap();
        let found = look(home.path(), 20);
        program.kill().unwrap();
        program.wait().unwrap();
        let kept: Vec<_> = found.iter().map(|f| f.kept).collect();
        assert_eq!(
            kept,
            [
                Some("a program is started from it"),
                Some("being built"),
                Some("running"),
                Some("a program is started from it")
            ]
        );
    }
    #[test]
    fn files_kept_in_git_stay() {
        let home = tempfile::tempdir().unwrap();
        let target = project(home.path(), "a");
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(target.parent().unwrap())
                    .status()
                    .unwrap()
                    .success()
            )
        };
        git(&["init", "-q"]);
        assert_eq!(look(home.path(), 20)[0].kept, None);
        git(&["add", "-f", "target/debug/deps/a.o"]);
        assert_eq!(look(home.path(), 20)[0].kept, Some("has files kept in git"));
    }
    #[test]
    fn a_nearly_full_drive_waits_less() {
        assert_eq!((days(30, 100), days(15, 100), days(14, 100), days(0, 0)), (14, 14, 3, 14));
    }
}
