//! A chat's title follows what it is about now. While an answer is being written, a small separate request names the
//! chat from the owner's latest messages: with the first answer, then after every third message.
use super::{Chat, inbox_lock, load, messages, save, turns};
use anyhow::Result;
use asscode_providers::Provider;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
    time::Duration,
};

const EVERY: usize = 3;
const LONGEST: usize = 60;

/// The owner's messages, oldest first.
fn asked(store: &Path, id: &str) -> Vec<String> {
    messages(store, id).into_iter().filter(|m| m.role == "you" || m.role == "steer").map(|m| m.text).collect()
}

fn due(chat: &Chat, asked: usize) -> bool {
    asked > 0 && (chat.titled == 0 || asked >= chat.titled + EVERY)
}

fn cut(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", flat[..end].trim_end()),
        None => flat,
    }
}

/// What the small request gets: the current title and the start of the last messages, never answers or tool output.
fn prompt(current: &str, asked: &[String]) -> String {
    let mut text = format!("Current title: {current}\n\nThe owner's latest messages, oldest first:\n");
    for message in &asked[asked.len().saturating_sub(4)..] {
        text.push_str(&format!("- {}\n", cut(message, 700)));
    }
    text
}

/// One plain line of a sensible length, or nothing.
fn clean(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line = line.trim_start_matches("Title:").trim_matches(|c: char| c.is_whitespace() || "\"'`*#“”.".contains(c));
    let line: String = line.chars().filter(|c| !c.is_control()).collect();
    (!line.is_empty() && line.chars().count() <= LONGEST * 2).then(|| cut(&line, LONGEST))
}

/// Without a hosted plan nothing extra is sent: the latest message that says something is the title.
fn local(asked: &[String]) -> Option<String> {
    let text = asked.iter().rev().find(|text| text.split_whitespace().count() >= 4).or(asked.last())?;
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    clean(&cut(line, LONGEST - 1))
}

fn store_title(store: &Path, id: &str, title: Option<String>, asked: usize) -> Result<()> {
    let _guard = inbox_lock(&super::dir(store, id)?)?;
    let mut chat = load(store, id)?;
    if let Some(title) = title {
        chat.title = title;
    }
    // Also after a failure, so a provider in trouble is not asked again with every message.
    chat.titled = asked;
    save(store, &chat)
}

/// Runs beside the turn worker. `done` closes when the worker has finished. `name` sends the request: provider, model,
/// prompt and a private folder.
pub(super) fn keep_current(
    store: &Path,
    id: &str,
    done: &Receiver<()>,
    name: impl FnOnce(Provider, Option<&str>, &str, &Path) -> Result<String>,
) -> Result<()> {
    let chat = load(store, id)?;
    let asked = asked(store, id);
    if !due(&chat, asked.len()) {
        return Ok(());
    }
    if chat.provider == Provider::Ollama {
        return store_title(store, id, local(&asked), asked.len());
    }
    // Only once the answer itself is coming in: its checks (sign-in, plan limits, built-in tools off) have passed.
    let turn = turns(store, id).pop().map(|(_, turn)| turn).unwrap_or_default();
    let started = |turn: &PathBuf| turn.join("stream.txt").metadata().is_ok_and(|meta| meta.len() > 0);
    while !started(&turn) {
        if done.recv_timeout(Duration::from_millis(200)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            break;
        }
    }
    if !started(&turn) {
        return Ok(());
    }
    let answer = name(chat.provider, chat.model.as_deref(), &prompt(&chat.title, &asked), &turn.join("title"));
    store_title(store, id, answer.ok().and_then(|answer| clean(&answer)), asked.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{create, send};

    #[test]
    fn titles_are_cleaned_and_bounded() {
        assert_eq!(clean("\n \"Glass shadows and Flux\"\nbecause").as_deref(), Some("Glass shadows and Flux"));
        assert_eq!(clean("**Title**").as_deref(), Some("Title"));
        assert_eq!(clean(" \n"), None);
        assert_eq!(clean(&"word ".repeat(60)), None, "an essay is not a title");
        assert_eq!(
            local(&["Fix the panel please now".into(), "yes".into()]).as_deref(),
            Some("Fix the panel please now")
        );
        let long = prompt("Old", &["é".repeat(9000), "b".into()]);
        assert!(long.len() < 2000 && long.contains("Current title: Old") && long.ends_with("- b\n"));
    }

    #[test]
    fn a_chat_is_renamed_with_the_first_answer_and_every_third_message() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = tmp.path();
        let id = create(store, Provider::Claude, None, None)?.id;
        let mut names = 0;
        let mut round = |text: &str, streams: bool, answer: Result<String>| -> Result<(String, usize)> {
            let turn = send(store, &id, text)?;
            if streams {
                std::fs::write(store.join(format!("chats/{id}/turns/{turn}/stream.txt")), "Hello")?;
            }
            let (finished, done) = std::sync::mpsc::channel();
            drop(finished);
            keep_current(store, &id, &done, |_, _, prompt, _| {
                assert!(prompt.contains(text));
                names += 1;
                answer
            })?;
            Ok((load(store, &id)?.title, names))
        };
        let ok = |text: &str| Ok(text.to_owned());
        assert_eq!(round("the shadows are gone", false, ok("x"))?, ("the shadows are gone".into(), 0), "not sent");
        assert_eq!(round("again", true, ok("Glass shadows"))?, ("Glass shadows".into(), 1));
        assert_eq!(round("b", true, ok("x"))?.1, 1);
        assert_eq!(round("c", true, ok("x"))?.1, 1);
        assert_eq!(round("now the wallpaper", true, ok("Wallpaper pause"))?, ("Wallpaper pause".into(), 2));
        for text in ["d", "e"] {
            round(text, true, ok("x"))?;
        }
        let failed = round("f", true, Err(anyhow::anyhow!("no plan left")))?;
        assert_eq!(failed, ("Wallpaper pause".into(), 3), "a failure keeps the title");
        assert_eq!(round("g", true, ok("x"))?.1, 3, "and is not retried at once");
        Ok(())
    }

    #[test]
    fn a_title_given_during_an_answer_outlives_the_end_of_the_turn() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = tmp.path();
        let id = create(store, Provider::Claude, None, None)?.id;
        let turn = send(store, &id, "start")?;
        super::super::work(store, &id, turn, |_, _, _, _| {
            store_title(store, &id, Some("Named meanwhile".into()), 1).unwrap();
            Ok("answer".into())
        })?;
        let chat = load(store, &id)?;
        assert_eq!((chat.title.as_str(), chat.titled), ("Named meanwhile", 1));
        Ok(())
    }
}
