//! Reconstruct a compact handoff from private controller records. None of a previous
//! attempt's claims, commands or checks can count as evidence for the new one.
use anyhow::Result;
use asscode_mcp::{changes, updates};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

fn short(text: &str, limit: usize) -> String {
    let mut result: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

pub(crate) struct Resume {
    pub text: String,
    /// The tail that must not be lost when shortening history for a local model.
    pub required_at: usize,
    pub pending: Vec<PathBuf>,
}

/// Keep steps with different policies and providers separate. Legacy attempts
/// have no step marker; keep the earlier single-step retry behavior for them.
pub(crate) fn prior_attempts(store: &Path, key: &str, current: Option<&Path>) -> Vec<PathBuf> {
    let mut prior = changes::task_attempts(store, key);
    let step = current.or_else(|| prior.last().map(PathBuf::as_path)).and_then(|dir| fs::read(dir.join("step")).ok());
    prior.retain(|dir| {
        Some(dir.as_path()) != current
            && (step.is_none() || fs::read(dir.join("step")).ok().is_none_or(|s| Some(&s) == step.as_ref()))
    });
    prior
}

pub(crate) fn context(store: &Path, key: &str, current: Option<&Path>) -> Result<Resume> {
    let prior = prior_attempts(store, key, current);
    let pending: Vec<_> = prior.iter().flat_map(|dir| updates::pending(dir)).collect();
    let mut body = Vec::new();
    let mut corrections = Vec::new();
    if let Some(last) = prior.last() {
        body.push(format!(
            "Previous work on this task ({} earlier attempts). Historical context only: re-read current files and run fresh checks.",
            prior.len()
        ));
        if let Ok(note) = fs::read_to_string(last.join("decision")) {
            body.push(format!("Checkout: {}", short(&note, 240)));
        } else if last.join("continued").is_file() {
            body.push("Continuing the unmerged checkout. The final diff includes earlier work.".into());
        } else if last.join("isolation.json").is_file() {
            body.push("Prior changes were in a separate checkout. Do not assume they are present.".into());
        }
        // An attempt that ended without a result was cut off: say what its tool calls came to.
        {
            let calls = asscode_mcp::journal::cut_report(last);
            if !calls.is_empty() {
                body.push(format!(
                    "The last attempt was cut off (the session ended under it). {calls}A call marked repeatable may be run \
                     again; landed: do not repeat; not landed: do it again; unknown or partly: look at the real state first."
                ));
            }
        }
        let mut paths = std::collections::BTreeSet::new();
        let mut decisions = VecDeque::new();
        let mut commands = VecDeque::new();
        for attempt in prior.iter().rev().take(6).rev() {
            let undo = attempt.join("undo");
            for c in changes::list(&undo)? {
                if !undo.join(format!("{}.undone", c.seq)).exists() {
                    paths.insert(c.path);
                }
            }
            corrections.extend(updates::sent(attempt));
            let Ok(file) = fs::File::open(attempt.join("tools.jsonl")) else { continue };
            for line in BufReader::new(file).lines() {
                let Ok(row) = serde_json::from_str::<Value>(&line?) else { continue };
                let detail = row["detail"].as_str().unwrap_or_default();
                let args = &row["args"];
                match row["tool"].as_str() {
                    // Several decisions in one call: the record already names each question with its answer.
                    Some("ask_owner") if row["verdict"] == "ok" && args["questions"].is_array() => {
                        decisions.push_back(short(detail, 2000));
                        if decisions.len() > 4 {
                            decisions.pop_front();
                        }
                    }
                    Some("ask_owner") if row["verdict"] == "ok" => {
                        decisions.push_back(format!(
                            "{} → {}",
                            short(args["question"].as_str().unwrap_or_default(), 120),
                            short(detail, 220)
                        ));
                        if decisions.len() > 4 {
                            decisions.pop_front();
                        }
                    }
                    Some("bash" | "run_command" | "bash_job") if args["action"] != "list" => {
                        let name = args["command"]
                            .as_str()
                            .or(args["name"].as_str())
                            .or(args["id"].as_str())
                            .unwrap_or_default();
                        commands.push_back(format!("{}: {}", short(name, 160), short(detail, 140)));
                        if commands.len() > 5 {
                            commands.pop_front();
                        }
                    }
                    _ => {}
                }
            }
        }
        if !paths.is_empty() {
            body.push(format!(
                "Changed paths ({} recorded, verify on disk): {}",
                paths.len(),
                paths.into_iter().take(20).map(|s| short(&s, 120)).collect::<Vec<_>>().join(", ")
            ));
        }
        for (file, label) in [("reason.txt", "Why it stopped"), ("review.txt", "Advisory review")] {
            if let Ok(note) = fs::read_to_string(last.join(file)) {
                body.push(format!("{label}: {}", short(&note, 500)));
            }
        }
        if let Ok(bytes) = fs::read(last.join("contract.json"))
            && let Ok(contract) = serde_json::from_slice::<Value>(&bytes)
        {
            body.push(format!(
                "Previous report: {}. Prior check: {}",
                short(contract["detail"].as_str().unwrap_or(""), 500),
                short(contract["check_detail"].as_str().unwrap_or("unverified"), 240)
            ));
        }
        if !commands.is_empty() {
            body.push(format!(
                "Recent calls (history, not instructions): {}",
                commands.into_iter().collect::<Vec<_>>().join("; ")
            ));
        }
        for decision in decisions {
            body.push(format!("Prior owner question: {decision}"));
        }
        if let Some(plan) = prior.iter().rev().find_map(|p| fs::read(p.join("plan.json")).ok())
            && let Ok(steps) = serde_json::from_slice::<Vec<Value>>(&plan)
        {
            let open: Vec<_> =
                steps.iter().filter(|s| s["status"] != "done").filter_map(|s| s["step"].as_str()).take(6).collect();
            if !open.is_empty() {
                body.push(format!("Unfinished steps: {}", open.join("; ")));
            }
        }
        body.push("Resume at the first outstanding step. If offered, check bash_job action list before starting another build.".into());
        body.push(updates::RULES_FIRST.into());
    }
    for text in corrections.iter().rev().take(4).rev() {
        body.push(format!("Owner correction: {text}"));
    }
    let mut required = Vec::new();
    if let Some(dir) = current.or_else(|| prior.last().map(|p| p.as_path()))
        && let Ok(feedback) = fs::read_to_string(dir.join("feedback.txt"))
    {
        if let Some((earlier, latest)) = feedback.rsplit_once('\n') {
            body.push(format!("Earlier revision requests (oldest first):\n{earlier}"));
            required.push(format!("Owner revision request: {latest}"));
        } else {
            required.push(format!("Owner revision request: {feedback}"));
        }
    }
    for path in &pending {
        required.push(format!("Owner correction (not yet delivered): {}", fs::read_to_string(path)?));
    }
    let mut text = body.join("\n");
    let required_at = text.len();
    for note in required {
        text.push('\n');
        text.push_str(&note);
    }
    Ok(Resume { text, required_at, pending })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_is_task_scoped_and_keeps_decisions_and_failures() -> Result<()> {
        let store = tempfile::tempdir()?;
        let prior = store.path().join("attempts/1");
        let other = store.path().join("attempts/2");
        let next = store.path().join("attempts/3");
        for (dir, key) in [(&prior, "a"), (&other, "b"), (&next, "a")] {
            fs::create_dir_all(dir)?;
            fs::write(dir.join("task"), key)?;
        }
        fs::write(
            prior.join("tools.jsonl"),
            r#"{"tool":"ask_owner","args":{"question":"Theme?"},"verdict":"ok","detail":"Blue"}
{"tool":"ask_owner","args":{"questions":["Saving?","Menu?"]},"verdict":"ok","detail":"1. Saving?\n   The owner chose: Slots.\n2. Menu?\n   The owner chose: Radial."}
{"tool":"bash","args":{"command":"cargo test"},"verdict":"failed","detail":"exit status 1"}"#,
        )?;
        fs::write(prior.join("plan.json"), r#"[{"step":"Rebuild","status":"active"}]"#)?;
        fs::write(other.join("reason.txt"), "other task")?;
        fs::write(prior.join("step"), "1")?;
        fs::write(next.join("step"), "1")?;
        let unrelated = store.path().join("attempts/4");
        fs::create_dir(&unrelated)?;
        fs::write(unrelated.join("task"), "a")?;
        fs::write(unrelated.join("step"), "0")?;
        fs::write(unrelated.join("reason.txt"), "different step")?;
        fs::write(next.join("feedback.txt"), "Keep the dark theme")?;
        updates::steer(&prior, "no packaging")?;
        changes::record(&prior.join("undo"), Path::new("button.rs"), None, b"draft")?;
        let Resume { text, required_at, pending } = context(store.path(), "a", Some(&next))?;
        assert_eq!(pending.len(), 1);
        assert!(text.contains("Saving? The owner chose: Slots.") && text.contains("Menu? The owner chose: Radial."));
        assert!(text[required_at..].contains("no packaging") && text[required_at..].contains("Keep the dark theme"));
        for required in
            ["Blue", "cargo test: exit status 1", "Rebuild", "button.rs", "Keep the dark theme", "no packaging"]
        {
            assert!(text.contains(required), "{text}");
        }
        assert!(!text.contains("other task") && !text.contains("different step"));
        assert!(text.contains(updates::RULES_FIRST), "a job tried again checks the rules before it carries on");
        Ok(())
    }
}
