//! Folders a model asked to show the owner (the `open_path` tool). The tool runs inside a CLI that passes only some
//! environment variables to it, so it cannot reach the owner's desktop session itself: it records the (already
//! checked) folder here, the AssCode window opens it in the owner's file manager and writes the outcome back.
//! `STORE/opens/<id>.json` while waiting, `<id>.done.json` with the outcome (read and removed by the tool).
use crate::storage::{self, write_new};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Request {
    pub id: String,
    /// The real, absolute folder (the tool resolved and checked it).
    pub folder: PathBuf,
    pub time: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Outcome {
    pub opened: bool,
    /// Why it was not opened.
    #[serde(default)]
    pub error: String,
}

fn dir(store: &Path) -> PathBuf {
    store.join("opens")
}

fn valid_id(id: &str) -> Result<()> {
    ensure!(
        id.len() <= 40 && id.starts_with('o') && id[1..].bytes().all(|byte| byte.is_ascii_digit()),
        "bad request id"
    );
    Ok(())
}

/// Record a folder to open; returns the request id.
pub fn request(store: &Path, folder: &Path) -> Result<String> {
    ensure!(folder.is_absolute(), "the folder must be an absolute path");
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let id = format!("o{}", time.as_nanos());
    fs::create_dir_all(dir(store))?;
    let record = Request { id: id.clone(), folder: folder.to_path_buf(), time: time.as_secs() };
    write_new(&dir(store).join(format!("{id}.json")), &serde_json::to_vec(&record)?)?;
    Ok(id)
}

/// Requests waiting for the window, oldest first.
pub fn pending(store: &Path) -> Vec<Request> {
    let mut found: Vec<Request> = fs::read_dir(dir(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.ends_with(".json") && !name.ends_with(".done.json"))
        })
        .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path()).ok()?).ok())
        .collect();
    found.sort_by_key(|request| (request.time, request.id.clone()));
    found
}

/// The window's outcome for a request.
pub fn finish(store: &Path, id: &str, outcome: &Outcome) -> Result<()> {
    valid_id(id)?;
    let path = dir(store).join(format!("{id}.json"));
    ensure!(path.is_file(), "that request is no longer waiting");
    write_new(&dir(store).join(format!("{id}.done.json")), &serde_json::to_vec(outcome)?)?;
    fs::remove_file(path).context("could not close the request")?;
    Ok(())
}

/// The outcome if there is one (the tool calls this while waiting).
pub fn take_outcome(store: &Path, id: &str) -> Option<Outcome> {
    valid_id(id).ok()?;
    storage::take(&dir(store).join(format!("{id}.done.json")))
}

/// The tool gave up waiting (no window): the request is withdrawn; an outcome that raced in is returned.
pub fn withdraw(store: &Path, id: &str) -> Option<Outcome> {
    valid_id(id).ok()?;
    let _ = fs::remove_file(dir(store).join(format!("{id}.json")));
    take_outcome(store, id)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_request_is_answered_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = super::request(store, std::path::Path::new("/projects/game")).unwrap();
        assert_eq!(super::pending(store).len(), 1);
        super::finish(store, &id, &super::Outcome { opened: true, error: String::new() }).unwrap();
        assert!(super::pending(store).is_empty());
        assert!(super::take_outcome(store, &id).unwrap().opened);
        assert!(super::take_outcome(store, &id).is_none());
        assert!(super::request(store, std::path::Path::new("relative")).is_err());
        let gone = super::request(store, std::path::Path::new("/x")).unwrap();
        assert!(super::withdraw(store, &gone).is_none() && super::pending(store).is_empty());
        assert!(super::finish(store, "../../etc", &super::Outcome::default()).is_err());
    }
}
