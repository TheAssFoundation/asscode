//! Short messages a model shows or says to the owner (the `tell_owner` tool). Like `opens`: the tool server cannot
//! reach the owner's desktop session, so it leaves the message here, and the AssCode window shows and speaks it and
//! writes the outcome back. `STORE/announcements/<id>.json` while waiting, `<id>.done.json` with the outcome.
use crate::storage::{self, now, write_new};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Characters in one message, at most.
pub const LIMIT: usize = 300;
/// A message older than this is not shown any more (its tool gave up waiting).
const STALE_SECS: u64 = 120;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub speak: bool,
    pub time: u64,
}

/// What happened; empty errors mean it worked.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Outcome {
    pub shown: bool,
    pub spoken: bool,
    #[serde(default)]
    pub error: String,
}

fn dir(store: &Path) -> PathBuf {
    store.join("announcements")
}

fn valid_id(id: &str) -> Result<()> {
    let digits = id.strip_prefix('a').unwrap_or_default();
    ensure!(!digits.is_empty() && id.len() <= 40 && digits.bytes().all(|byte| byte.is_ascii_digit()), "bad message id");
    Ok(())
}

/// The message on one line, without control characters.
pub fn clean(text: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    ensure!(!text.is_empty(), "the message is empty");
    ensure!(text.chars().count() <= LIMIT, "a message can be at most {LIMIT} characters");
    Ok(text)
}

pub fn request(store: &Path, text: &str, speak: bool) -> Result<String> {
    let id = format!("a{}", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos());
    fs::create_dir_all(dir(store))?;
    let message = Message { id: id.clone(), text: clean(text)?, speak, time: now() };
    write_new(&dir(store).join(format!("{id}.json")), &serde_json::to_vec(&message)?)?;
    Ok(id)
}

/// Take the oldest waiting message, so it is shown once even with two windows open.
pub fn take(store: &Path) -> Option<Message> {
    let mut waiting: Vec<(Message, PathBuf)> = fs::read_dir(dir(store))
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.ends_with(".json") && !name.ends_with(".done.json"))
        })
        .filter_map(|entry| Some((serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?, entry.path())))
        .collect();
    waiting.sort_by(|a: &(Message, PathBuf), b| a.0.id.cmp(&b.0.id));
    waiting
        .into_iter()
        .find_map(|(message, path)| fs::remove_file(path).is_ok().then_some(message))
        .filter(|message| now().saturating_sub(message.time) <= STALE_SECS && clean(&message.text).is_ok())
}

pub fn finish(store: &Path, id: &str, outcome: &Outcome) -> Result<()> {
    valid_id(id)?;
    write_new(&dir(store).join(format!("{id}.done.json")), &serde_json::to_vec(outcome)?)
        .context("could not report the message's outcome")
}

pub fn take_outcome(store: &Path, id: &str) -> Option<Outcome> {
    valid_id(id).ok()?;
    storage::take(&dir(store).join(format!("{id}.done.json")))
}

/// The tool gives up. True when no window had taken the message, so nothing was shown.
pub fn withdraw(store: &Path, id: &str) -> bool {
    valid_id(id).is_ok() && fs::remove_file(dir(store).join(format!("{id}.json"))).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_taken_once_and_answered() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = request(store, "  build\n\u{7}done ", true).unwrap();
        let message = take(store).unwrap();
        assert_eq!((message.text.as_str(), message.speak), ("build done", true));
        assert!(take(store).is_none() && !withdraw(store, &id), "taken once");
        finish(store, &id, &Outcome { shown: true, spoken: true, error: String::new() }).unwrap();
        assert!(take_outcome(store, &id).unwrap().spoken && take_outcome(store, &id).is_none());
        let gone = request(store, "x", false).unwrap();
        assert!(withdraw(store, &gone) && take(store).is_none());
        assert!(request(store, " \n", false).is_err() && request(store, &"x".repeat(301), false).is_err());
        assert!(
            finish(store, "../x", &Outcome::default()).is_err() && finish(store, "a", &Outcome::default()).is_err()
        );
    }
}
