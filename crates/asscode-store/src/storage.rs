use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde::de::DeserializeOwned;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// Write a file that only its one writer names (requests and outcomes, named by id): whoever reads the folder sees it
/// whole or not at all. An older file of that name is replaced; a write that is still going on is an error.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    Ok(())
}

/// Create a file only the owner can read; an existing one is an error.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Read an outcome and remove its file; None while there is none.
pub(crate) fn take<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let outcome = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let _ = fs::remove_file(path);
    Some(outcome)
}

/// Replace a file as a whole: the new contents go to a temporary file in the same folder, reach the disk, and are
/// then renamed over the old file. A crash at any point leaves the old file or the new one, never a half-written
/// one; a leftover `.NAME.*.new` means that write did not happen and is ignored by every reader.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let name = path.file_name().and_then(|name| name.to_str()).ok_or(ErrorKind::InvalidInput)?;
    let temporary = parent.join(format!(".{name}.{}.new", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let written = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        // The rename itself must survive a power cut too.
        fs::File::open(parent)?.sync_all()
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

pub fn private_dir(path: &Path, create: bool) -> Result<()> {
    if create {
        match DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).context("cannot create store directory"),
        }
    }
    let metadata = fs::symlink_metadata(path).context("cannot open store directory")?;
    ensure!(
        metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0,
        "store directory must be private (mode 0700) and must not be a symlink"
    );
    Ok(())
}

pub fn database(directory: &Path, name: &str, create: bool) -> Result<Connection> {
    private_dir(directory, create)?;
    let path = directory.join(name);
    let mode = if create {
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).context("cannot create database"),
        }
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let metadata = fs::symlink_metadata(&path).context("cannot open database")?;
    ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
        "database must be a private regular file"
    );
    let connection = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", true)?;
    Ok(connection)
}

#[cfg(test)]
mod atomic_tests {
    use super::*;

    /// A writer killed at any moment leaves a file that is one of the complete versions.
    #[test]
    fn a_killed_writer_leaves_a_whole_file() {
        if let Some(target) = std::env::var_os("ASSCODE_ATOMIC_CHILD") {
            let target = std::path::PathBuf::from(target);
            for round in 0u64..u64::MAX {
                let body = format!("{{\"round\":{round},\"fill\":\"{}\"}}", "x".repeat(200_000));
                write_atomic(&target, body.as_bytes()).unwrap();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("state.json");
        write_atomic(&target, b"{\"round\":-1,\"fill\":\"\"}").unwrap();
        let mut last = -1;
        for kill_after in 0..25u64 {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "storage::atomic_tests::a_killed_writer_leaves_a_whole_file", "--nocapture"])
                .env("ASSCODE_ATOMIC_CHILD", &target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(15 + kill_after * 7));
            child.kill().unwrap();
            child.wait().unwrap();
            let value: serde_json::Value = serde_json::from_slice(&fs::read(&target).unwrap()).expect("a whole file");
            let round = value["round"].as_i64().unwrap();
            assert!(value["fill"].as_str().is_some_and(|fill| fill.len() == 200_000 || round == -1));
            last = last.max(round);
        }
        assert!(last >= 0, "the writer never got to write");
        // What a killed writer left behind is only ever a temporary file beside the state.
        for entry in fs::read_dir(dir.path()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(name == "state.json" || (name.starts_with(".state.json.") && name.ends_with(".new")), "{name}");
        }
    }
}
