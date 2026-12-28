//! Questions a model asks the owner (the `ask_owner` tool): a decision with a few concrete options. The desktop shows
//! each pending question and writes the owner's answer; the tool call waits for it.
//! `STORE/questions/<id>.json` while pending, `<id>.answer.json` once answered (read and removed by the asker).
//! Decisions asked together are separate records with the same `group`; the desktop shows them in one window and
//! hands all answers over at once.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Question {
    pub id: String,
    pub question: String,
    pub options: Vec<Choice>,
    /// The owner may pick more than one option.
    #[serde(default)]
    pub multiple: bool,
    /// The run folder of the job or chat turn that asked (the desktop names the job or chat from it).
    pub origin: PathBuf,
    pub time: u64,
    /// Shared by the questions of one call; empty for a question asked alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// How many questions that call asked (0 or 1: this one alone).
    #[serde(default)]
    pub of: usize,
}

impl Question {
    /// What the desktop shows as one window: the group, or the question itself.
    pub fn window_key(&self) -> &str {
        if self.group.is_empty() { &self.id } else { &self.group }
    }
}

/// One decision to ask.
#[derive(Clone, Debug)]
pub struct Ask {
    pub question: String,
    pub options: Vec<Choice>,
    pub multiple: bool,
}

/// The most decisions one call may ask.
pub const MOST: usize = 6;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Answer {
    /// Labels of the chosen options.
    pub chosen: Vec<String>,
    /// The owner's own words, if any.
    #[serde(default)]
    pub text: String,
    /// The owner chose not to answer.
    #[serde(default)]
    pub skipped: bool,
}

fn dir(store: &Path) -> PathBuf {
    store.join("questions")
}

fn valid_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "bad question id"
    );
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension(format!("tmp{}", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    Ok(())
}

/// Check and record a question; returns its id.
pub fn ask(store: &Path, question: &str, options: Vec<Choice>, multiple: bool, origin: &Path) -> Result<String> {
    Ok(ask_all(store, vec![Ask { question: question.into(), options, multiple }], origin)?.remove(0))
}

fn check(question: &str, options: &[Choice]) -> Result<()> {
    ensure!(!question.is_empty() && question.chars().count() <= 2000, "the question must be 1 to 2000 characters");
    ensure!((2..=6).contains(&options.len()), "give 2 to 6 options");
    let mut labels = std::collections::HashSet::new();
    for option in options {
        let label = option.label.trim();
        ensure!(
            !label.is_empty() && label.chars().count() <= 120,
            "each option needs a label of at most 120 characters"
        );
        ensure!(option.description.chars().count() <= 600, "an option's description can be at most 600 characters");
        ensure!(labels.insert(label.to_owned()), "two options have the same label");
    }
    ensure!(!question.contains('\0'), "the question contains a NUL byte");
    Ok(())
}

/// Check and record decisions asked together (all of them, or none if one is refused); returns their ids in order.
pub fn ask_all(store: &Path, asks: Vec<Ask>, origin: &Path) -> Result<Vec<String>> {
    ensure!((1..=MOST).contains(&asks.len()), "ask 1 to {MOST} questions at once");
    let many = asks.len() > 1;
    let mut texts = std::collections::HashSet::new();
    for (index, ask) in asks.iter().enumerate() {
        check(ask.question.trim(), &ask.options)
            .with_context(|| if many { format!("question {}", index + 1) } else { "this question".into() })?;
        ensure!(texts.insert(ask.question.trim().to_owned()), "two questions are the same");
    }
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let group = format!("q{}", time.as_nanos());
    let of = asks.len();
    fs::create_dir_all(dir(store))?;
    let mut ids: Vec<String> = Vec::new();
    for (index, ask) in asks.into_iter().enumerate() {
        let id = if many { format!("{group}-{index}") } else { group.clone() };
        let trimmed = |option: Choice| Choice {
            label: option.label.trim().into(),
            description: option.description.trim().into(),
        };
        let record = Question {
            id: id.clone(),
            question: ask.question.trim().into(),
            options: ask.options.into_iter().map(trimmed).collect(),
            multiple: ask.multiple,
            origin: origin.to_path_buf(),
            time: time.as_secs(),
            group: if many { group.clone() } else { String::new() },
            of,
        };
        if let Err(error) = write_new(&dir(store).join(format!("{id}.json")), &serde_json::to_vec(&record)?) {
            for id in &ids {
                withdraw(store, id);
            }
            return Err(error);
        }
        ids.push(id);
    }
    Ok(ids)
}

/// Questions waiting for the owner, oldest first.
pub fn pending(store: &Path) -> Vec<Question> {
    let mut found: Vec<Question> = fs::read_dir(dir(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.ends_with(".json") && !name.ends_with(".answer.json"))
        })
        .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path()).ok()?).ok())
        .collect();
    found.sort_by_key(|question| (question.time, question.id.clone()));
    found
}

/// The questions of the oldest call that waits, in order: one, or all that were asked together. A group still being
/// written (this runs beside the asker) is left for the next look.
pub fn next_window(store: &Path) -> Vec<Question> {
    let waiting = pending(store);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    for first in &waiting {
        let together: Vec<Question> =
            waiting.iter().filter(|question| question.window_key() == first.window_key()).cloned().collect();
        if together.len() >= first.of || now.saturating_sub(first.time) > 3 {
            return together;
        }
    }
    Vec::new()
}

/// The owner's answer: checked against the question's options, then handed to the waiting tool call.
pub fn answer(store: &Path, id: &str, answer: &Answer) -> Result<()> {
    answer_all(store, &[(id.to_owned(), answer.clone())])
}

/// Answers to questions shown together: all are checked before any is handed over.
pub fn answer_all(store: &Path, answers: &[(String, Answer)]) -> Result<()> {
    for (id, answer) in answers {
        check_answer(store, id, answer)?;
    }
    for (id, answer) in answers {
        write_new(&dir(store).join(format!("{id}.answer.json")), &serde_json::to_vec(answer)?)?;
        fs::remove_file(dir(store).join(format!("{id}.json")))?;
    }
    Ok(())
}

fn check_answer(store: &Path, id: &str, answer: &Answer) -> Result<()> {
    valid_id(id)?;
    let path = dir(store).join(format!("{id}.json"));
    let question: Question = serde_json::from_slice(&fs::read(&path).context("that question is no longer waiting")?)?;
    if !answer.skipped {
        ensure!(!answer.chosen.is_empty() || !answer.text.trim().is_empty(), "pick an option or type an answer");
        ensure!(question.multiple || answer.chosen.len() <= 1, "this question takes one option");
        for chosen in &answer.chosen {
            ensure!(question.options.iter().any(|option| option.label == *chosen), "unknown option");
        }
        ensure!(answer.text.chars().count() <= 4000, "the answer is too long");
    }
    Ok(())
}

/// Take the answer if there is one (the asker calls this while waiting).
pub fn take_answer(store: &Path, id: &str) -> Option<Answer> {
    valid_id(id).ok()?;
    let path = dir(store).join(format!("{id}.answer.json"));
    let answer = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    let _ = fs::remove_file(path);
    Some(answer)
}

/// The asker gave up waiting: the question is withdrawn (an answer that raced in is returned).
pub fn withdraw(store: &Path, id: &str) -> Option<Answer> {
    if valid_id(id).is_err() {
        return None;
    }
    let _ = fs::remove_file(dir(store).join(format!("{id}.json")));
    take_answer(store, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Vec<Choice> {
        vec![
            Choice { label: "Slots (Recommended)".into(), description: "Three save slots".into() },
            Choice { label: "Autosave".into(), description: String::new() },
        ]
    }

    #[test]
    fn decisions_asked_together_are_shown_and_answered_together() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let one = |question: &str| Ask { question: question.into(), options: options(), multiple: false };
        let alone = ask(store, "Older, alone?", options(), false, Path::new("/x")).unwrap();
        let ids = ask_all(store, vec![one("Saving?"), one("Loading?"), one("Menu?")], Path::new("/x")).unwrap();
        assert_eq!(next_window(store).iter().map(|q| &q.id).collect::<Vec<_>>(), [&alone], "never mixed");
        withdraw(store, &alone);
        let shown = next_window(store);
        assert_eq!(shown.iter().map(|q| q.question.as_str()).collect::<Vec<_>>(), ["Saving?", "Loading?", "Menu?"]);

        let pick = |label: &str| Answer { chosen: vec![label.into()], ..Default::default() };
        let bad = [(ids[0].clone(), pick("Autosave")), (ids[1].clone(), pick("Nope"))];
        assert!(answer_all(store, &bad).is_err());
        assert_eq!(pending(store).len(), 3, "one bad answer hands nothing over");
        let skip = Answer { skipped: true, ..Default::default() };
        let good =
            [(ids[0].clone(), pick("Autosave")), (ids[1].clone(), skip), (ids[2].clone(), pick("Slots (Recommended)"))];
        answer_all(store, &good).unwrap();
        assert!(pending(store).is_empty());
        assert_eq!(take_answer(store, &ids[0]).unwrap().chosen, ["Autosave"]);
        assert!(take_answer(store, &ids[1]).unwrap().skipped);

        let few = Ask { question: "Few?".into(), options: vec![options()[0].clone()], multiple: false };
        let error = format!("{:#}", ask_all(store, vec![one("Fine?"), few], Path::new("/x")).unwrap_err());
        assert!(error.contains("question 2") && pending(store).is_empty(), "all or none: {error}");
        assert!(ask_all(store, vec![one("Same?"), one("Same?")], Path::new("/x")).is_err());
        assert!(ask_all(store, (0..7).map(|n| one(&format!("{n}?"))).collect(), Path::new("/x")).is_err());
        assert!(ask_all(store, vec![], Path::new("/x")).is_err());
    }

    #[test]
    fn a_group_still_being_written_waits() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let one = |question: &str| Ask { question: question.into(), options: options(), multiple: false };
        let ids = ask_all(store, vec![one("A?"), one("B?")], Path::new("/x")).unwrap();
        let second = super::dir(store).join(format!("{}.json", ids[1]));
        let bytes = fs::read(&second).unwrap();
        fs::remove_file(&second).unwrap();
        assert!(next_window(store).is_empty());
        fs::write(&second, bytes).unwrap();
        assert_eq!(next_window(store).len(), 2);
    }

    #[test]
    fn ask_answer_take() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = ask(store, "How should saving work?", options(), false, Path::new("/x")).unwrap();
        assert_eq!(pending(store).len(), 1);
        assert!(take_answer(store, &id).is_none());
        assert!(
            answer(store, &id, &Answer { chosen: vec!["Nope".into()], ..Default::default() }).is_err(),
            "unknown option"
        );
        assert!(
            answer(
                store,
                &id,
                &Answer { chosen: vec!["Autosave".into(), "Slots (Recommended)".into()], ..Default::default() }
            )
            .is_err(),
            "one option only"
        );
        assert!(answer(store, &id, &Answer::default()).is_err(), "empty answer");
        answer(store, &id, &Answer { chosen: vec!["Autosave".into()], text: "every 5 minutes".into(), skipped: false })
            .unwrap();
        assert!(pending(store).is_empty());
        assert_eq!(take_answer(store, &id).unwrap().text, "every 5 minutes");
        assert!(take_answer(store, &id).is_none(), "taken once");
        assert!(ask(store, "?", vec![options()[0].clone()], false, Path::new("/x")).is_err(), "needs two options");
        let id = ask(store, "Again?", options(), false, Path::new("/x")).unwrap();
        assert!(withdraw(store, &id).is_none() && pending(store).is_empty());
        assert!(
            answer(store, &id, &Answer { skipped: true, ..Default::default() }).is_err(),
            "withdrawn questions cannot be answered"
        );
    }
}
