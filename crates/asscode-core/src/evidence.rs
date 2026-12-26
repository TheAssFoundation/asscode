//! Evidence pages: one self-contained HTML file per job or chat, opened in the owner's own browser. Everything needed
//! is inside the file (images and videos embedded), so it can be moved, kept or attached. Model text is always escaped and the
//! page forbids scripts, so nothing a model wrote can run.
//! `STORE/evidence/<name>.html`.
use crate::{chat, queue::Queue};
use anyhow::{Context, Result};
use serde_json::Value;
use std::io::Write as IoWrite;
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

const STYLE: &str = r#"
body { margin: 0; background: #131927; color: #e9efff; font: 16px/1.5 system-ui, sans-serif }
main { max-width: 1100px; padding: 24px; margin: auto }
h1, h2, h3 { line-height: 1.15 }
h1 { margin-bottom: .2rem }
.sub { color: #9fb0cc; margin-top: 0 }
figure, section.card { margin: 1.25rem 0; padding: 1rem 1.2rem; border: 1px solid #405472; border-radius: 12px; background: #243249 }
figcaption, p { color: #cad6ea }
img, video { max-height: 78vh; object-fit: contain; display: block; width: 100%; max-width: 1136px; margin: .6rem 0; border-radius: 8px; background: #192135 }
table { border-collapse: collapse; width: 100%; font-size: 14px }
th, td { text-align: left; vertical-align: top; padding: .35rem .5rem; border-bottom: 1px solid #34465f }
th { color: #9fb0cc; font-weight: 600 }
code, pre { font: 13px/1.45 ui-monospace, "JetBrains Mono", monospace }
pre { background: #192135; padding: .8rem; border-radius: 8px; overflow-x: auto; white-space: pre-wrap; word-break: break-word }
.ok { color: #8fe3a3 } .bad { color: #ff9a9a } .warn { color: #ffd479 } .muted { color: #9fb0cc }
.add { color: #8fe3a3 } .del { color: #ff9a9a } .hunk { color: #8fb8ff }
.facts { display: grid; grid-template-columns: max-content 1fr; gap: .2rem 1rem }
.facts dt { color: #9fb0cc } .facts dd { margin: 0 }
.answer table { margin: .6rem 0 } .answer td, .answer th { border: 1px solid #34465f }
figure { overflow-wrap: anywhere }
details summary { cursor: pointer; color: #9fb0cc }
"#;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Markdown to HTML with any raw HTML from the model shown as text, never interpreted.
fn markdown(text: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, html};
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    use pulldown_cmark::{Tag, TagEnd};
    let mut link = false;
    let events = Parser::new_ext(text, options).filter_map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
        // Local links used to navigate back to this page with a #blocked fragment.
        Event::Start(Tag::Link { ref dest_url, .. }) => {
            link = dest_url.starts_with("https://") || dest_url.starts_with("http://");
            link.then_some(event)
        }
        Event::End(TagEnd::Link) => link.then_some(event),
        Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
        other => Some(other),
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

fn diff_html(diff: &str) -> String {
    let mut out = String::from("<pre>");
    for line in diff.lines() {
        let class = if line.starts_with("+++") || line.starts_with("---") {
            "muted"
        } else if line.starts_with('+') {
            "add"
        } else if line.starts_with('-') {
            "del"
        } else if line.starts_with("@@") {
            "hunk"
        } else {
            ""
        };
        let _ = writeln!(out, "<span class=\"{class}\">{}</span>", escape(line));
    }
    out.push_str("</pre>");
    out
}

fn image_type(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    [
        (".png", "image/png"),
        (".jpg", "image/jpeg"),
        (".jpeg", "image/jpeg"),
        (".gif", "image/gif"),
        (".webp", "image/webp"),
    ]
    .iter()
    .find(|(extension, _)| lower.ends_with(extension))
    .map(|(_, kind)| *kind)
}

fn is_video(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".mp4", ".webm", ".mkv", ".mov", ".avi", ".m4v", ".ogv"].iter().any(|extension| lower.ends_with(extension))
}

fn date(seconds: i64) -> String {
    // Local time through the C library (no process per timestamp).
    let time = seconds as libc::time_t;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&time, &mut parts) }.is_null() {
        return seconds.to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        parts.tm_year + 1900,
        parts.tm_mon + 1,
        parts.tm_mday,
        parts.tm_hour,
        parts.tm_min,
        parts.tm_sec
    )
}

/// Facts about one run folder (a job attempt or a chat turn).
#[derive(Default)]
struct Run {
    /// The workspace the run's tools worked in (from its mcp-job.json), if it had tools.
    workspace: Option<PathBuf>,
    calls: Vec<Value>,
    changes: Vec<asscode_mcp::changes::Change>,
    undo: PathBuf,
    result: Option<Value>,
    stopped: Option<String>,
    dispatch: Option<String>,
}

fn read_run(dir: &Path) -> Run {
    let calls = fs::read_to_string(dir.join("tools.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let undo = asscode_mcp::undo_dir(&dir.join("tools.jsonl"));
    let workspace = fs::read(dir.join("mcp-job.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<asscode_mcp::JobConfig>(&bytes).ok())
        .and_then(|job| asscode_policy::profile::Profile::load(&job.policy).ok())
        .map(|(profile, _)| profile.workspace);
    let dispatch = fs::read(dir.join("local-1.attempt.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|first| {
            let files = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|s| s.starts_with("local-"))
                .collect::<Vec<_>>();
            let count = |suffix: &str| files.iter().filter(|s| s.ends_with(suffix)).count();
            format!(
                "Ollama · {} · {} · {} attempts · {} completed · {}",
                first["model"].as_str().unwrap_or("unknown"),
                first["mode"].as_str().unwrap_or("unknown"),
                count(".attempt.json"),
                count(".complete.json"),
                if first["route"] == "guard" { "guard launches, internal requests unknown" } else { "HTTP requests" }
            )
        });
    Run {
        dispatch,
        workspace,
        calls,
        changes: asscode_mcp::changes::changes(&undo).unwrap_or_default(),
        undo,
        result: fs::read(dir.join("result.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()),
        stopped: fs::read_to_string(dir.join("reason.txt")).ok().map(|text| text.trim().to_owned()),
    }
}

fn calls_html(calls: &[Value]) -> String {
    if calls.is_empty() {
        return "<p class=\"muted\">No tool calls.</p>".into();
    }
    let mut out =
        String::from("<table><tr><th>Time</th><th>Tool</th><th>Result</th><th>Arguments</th><th>Detail</th></tr>");
    for call in calls {
        let verdict = asscode_mcp::checks::display_verdict(call);
        let class = match verdict {
            "ok" => "ok",
            "failed" | "refused" => "bad",
            _ => "warn",
        };
        let tool = call["tool"].as_str().unwrap_or("?");
        let context = if call["args"]["desktop"] == true { " (desktop)" } else { "" };
        let _ = write!(
            out,
            "<tr><td class=\"muted\">{}</td><td><code>{}</code></td><td class=\"{class}\">{}</td><td><code>{}</code></td><td>{}</td></tr>",
            escape(&date(call["time"].as_i64().unwrap_or(0))),
            escape(&format!("{tool}{context}")),
            escape(verdict),
            escape(&call["args"].to_string().chars().take(400).collect::<String>()),
            escape(&call["detail"].as_str().unwrap_or("").chars().take(400).collect::<String>()),
        );
    }
    out.push_str("</table>");
    out
}

fn changes_html(runs: &[&Run]) -> String {
    let changes: Vec<(&Run, &asscode_mcp::changes::Change)> =
        runs.iter().flat_map(|run| run.changes.iter().map(move |change| (*run, change))).collect();
    if changes.is_empty() {
        return String::new();
    }
    let mut out = String::from("<section class=\"card\"><h2>File changes</h2>");
    for (_, change) in changes {
        let checkpoint = &change.checkpoint;
        let state = if change.undone {
            "<span class=\"muted\">undone</span>"
        } else if checkpoint.deleted {
            "<span class=\"del\">deleted</span>"
        } else if checkpoint.existed {
            "<span class=\"warn\">changed</span>"
        } else {
            "<span class=\"add\">new</span>"
        };
        let _ = write!(out, "<h3><code>{}</code> {state}</h3>", escape(&checkpoint.path));
        if !is_video(&checkpoint.path) && image_type(&checkpoint.path).is_none() {
            out.push_str(&diff_html(&change.diff));
        }
    }
    out.push_str("</section>");
    out
}

/// What the page cannot vouch for, stated plainly.
fn caveats(runs: &[&Run], tools_on: bool) -> Vec<String> {
    let mut notes = Vec::new();
    if !tools_on && runs.iter().all(|run| run.calls.is_empty()) {
        notes.push("Ran without AssCode tools: the model could not read files or run anything, so any facts about files are its own claims.".into());
    }
    for run in runs {
        if let Some(note) = &run.dispatch {
            notes.push(note.clone());
        }
        if let Some(stopped) = &run.stopped {
            notes.push(format!("Stopped: {stopped}"));
        }
        // Judged again with the current detector (a stored flag may come from an older, stricter one).
        if run
            .result
            .as_ref()
            .and_then(|result| result["answer"].as_str())
            .is_some_and(asscode_providers::pretend_tool_calls)
        {
            notes.push(
                "The answer contains text that imitates tool calls; anything described there did not run.".into(),
            );
        }
    }
    let refused = runs.iter().flat_map(|run| &run.calls).filter(|call| call["verdict"] == "refused").count();
    if refused > 0 {
        notes.push(format!("{refused} tool call(s) were refused (see the table)."));
    }
    let web = runs
        .iter()
        .flat_map(|run| &run.calls)
        .filter(|call| call["tool"].as_str().is_some_and(|tool| tool.starts_with("web_")))
        .count();
    if web > 0 {
        notes.push(format!(
            "{web} web search or page read(s): web content is untrusted and was only used as information."
        ));
    }
    let undone = runs.iter().flat_map(|run| &run.changes).filter(|change| change.undone).count();
    if undone > 0 {
        notes.push(format!("{undone} file change(s) were undone afterwards."));
    }
    let external = runs.iter().flat_map(|run| &run.calls).filter(|call| call["verdict"] == "external").count();
    if external > 0 {
        notes.push(format!(
            "{external} call(s) went to the owner's own MCP servers, outside AssCode's sandbox and undo."
        ));
    }
    if runs
        .iter()
        .flat_map(|run| &run.calls)
        .any(|call| call["args"]["desktop"] == true && call["verdict"] != "refused")
    {
        notes.push("Desktop commands act directly on your computer. Their changes are outside AssCode's file diffs and Undo. A background launch or stop request is not a final result.".into());
    }
    notes.push("Tests or checks the model reports are only as good as the tool output on this page; nothing else was verified.".into());
    notes
}

fn header(title: &str, subtitle: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; media-src data:; style-src 'unsafe-inline'\">\n\
         <title>{}</title>\n<style>{STYLE}</style>\n<main>\n<h1>{}</h1>\n<p class=\"sub\">{}</p>\n",
        escape(title),
        escape(title),
        escape(subtitle)
    )
}

fn media_type(path: &str) -> Option<&'static str> {
    image_type(path).or_else(|| {
        Some(match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" => "video/mp4",
            "webm" => "video/webm",
            "ogv" => "video/ogg",
            "mkv" => "video/x-matroska",
            "mov" => "video/quicktime",
            "avi" => "video/x-msvideo",
            _ => return None,
        })
    })
}

// Stream the original checkpoints into the file without building a second copy of a movie in memory.
fn overview(out: &mut impl IoWrite, runs: &[&Run], answer: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let summary = answer.trim().split("\n\n").next().unwrap_or_default();
    let mut excerpt = summary.chars().take(600).collect::<String>();
    if excerpt.len() < summary.len() {
        excerpt.push('…');
    }
    let mut seen = std::collections::HashSet::new();
    let mut media = Vec::new();
    let (mut added, mut changed, mut deleted) = (0, 0, 0);
    for run in runs.iter().rev() {
        for change in run.changes.iter().rev() {
            let c = &change.checkpoint;
            if change.undone || !seen.insert(&c.path) {
                continue;
            }
            if c.deleted {
                deleted += 1;
                continue;
            }
            if c.existed {
                changed += 1;
            } else {
                added += 1;
            }
            if let Some(kind) = media_type(&c.path) {
                media.push((kind, c, run.undo.join(format!("{}.after", c.seq))));
            }
        }
    }
    write!(
        out,
        r#"<section class="card answer"><h2>Change summary</h2>{}<p>{added} new · {changed} changed · {deleted} deleted · {} recorded visuals</p></section>"#,
        markdown(&excerpt),
        media.len()
    )?;
    if !media.is_empty() {
        write!(out, "<h2>Visual evidence</h2>")?;
    }
    for (kind, c, path) in media {
        let label = escape(&c.path);
        write!(out, "<figure><figcaption>{label}</figcaption>")?;
        let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path);
        if let Ok(mut file) = file
            && file.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            let video = kind.starts_with("video/");
            if video {
                write!(out, r#"<video controls playsinline preload="metadata" src="data:{kind};base64,"#)?;
            } else {
                write!(out, r#"<img alt="{label}" src="data:{kind};base64,"#)?;
            }
            {
                let mut encoder =
                    base64::write::EncoderWriter::new(&mut *out, &base64::engine::general_purpose::STANDARD);
                std::io::copy(&mut file, &mut encoder)?;
                encoder.finish()?;
            }
            write!(out, "\">")?;
            if video {
                write!(
                    out,
                    "</video><small>If your browser cannot decode this format, choose Open videos in AssCode.</small>"
                )?;
            }
        } else {
            write!(out, "<p>Recorded media missing or empty.</p>")?;
        }
        write!(out, "</figure>")?;
    }
    Ok(())
}

fn write_page(store: &Path, name: &str, head: &str, body: &str, runs: &[&Run], answer: &str) -> Result<PathBuf> {
    let dir = store.join("evidence");
    fs::create_dir_all(&dir)?;
    let safe: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(120).collect();
    let path = dir.join(format!("{safe}.html"));
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    {
        let mut writer = std::io::BufWriter::new(temp.as_file_mut());
        writer.write_all(head.as_bytes())?;
        overview(&mut writer, runs, answer)?;
        write!(writer, "<details><summary>Report details</summary>{body}</details></main></html>")?;
        writer.flush()?;
    }
    temp.persist(&path)?;
    Ok(path)
}

fn facts(rows: &[(&str, String)]) -> String {
    let mut out = String::from("<dl class=\"facts\">");
    for (name, value) in rows {
        let _ = write!(out, "<dt>{}</dt><dd>{}</dd>", escape(name), escape(value));
    }
    out.push_str("</dl>");
    out
}

/// Videos a job or chat produced, for the system video player: the file in the workspace when it is still there,
/// else AssCode's own saved copy of what the model wrote.
fn videos_of(runs: &[Run]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for run in runs {
        for change in &run.changes {
            let checkpoint = &change.checkpoint;
            if change.undone || checkpoint.deleted || !is_video(&checkpoint.path) {
                continue;
            }
            let live =
                run.workspace.as_ref().map(|workspace| workspace.join(&checkpoint.path)).filter(|path| path.is_file());
            let saved = run.undo.join(format!("{}.after", checkpoint.seq));
            // The saved copy has no extension, and desktops pick the player by name: give it its real name.
            let named = || -> Option<PathBuf> {
                let name = Path::new(&checkpoint.path).file_name()?.to_str()?;
                let target = run.undo.parent()?.join("videos").join(format!("{}-{name}", checkpoint.seq));
                if !target.is_file() {
                    fs::create_dir_all(target.parent()?).ok()?;
                    fs::hard_link(&saved, &target).or_else(|_| fs::copy(&saved, &target).map(|_| ())).ok()?;
                }
                Some(target)
            };
            if let Some(path) = live.or_else(|| saved.is_file().then(named).flatten())
                && !found.contains(&path)
            {
                found.push(path);
            }
        }
    }
    found
}

/// Videos of a job (`key`) or chat (`chat-…` id).
pub fn videos(store: &Path, item: &str) -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = if item.starts_with("chat-") {
        let turns = store.join("chats").join(item).join("turns");
        fs::read_dir(&turns).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    } else {
        asscode_mcp::changes::task_attempts(store, item)
    };
    videos_of(&dirs.iter().map(|dir| read_run(dir)).collect::<Vec<_>>())
}

/// The evidence page of a job.
pub fn task_page(store: &Path, key: &str) -> Result<PathBuf> {
    let queue = Queue::open(store, false)?;
    let task = queue.list(true)?.into_iter().find(|task| task.key == key).context("no such job")?;
    let spec = queue.spec(key).ok();
    let dirs = asscode_mcp::changes::task_attempts(store, key);
    let attempts: Vec<Run> = dirs.iter().map(|dir| read_run(dir)).collect();
    let runs: Vec<&Run> = attempts.iter().collect();
    let last = attempts.iter().rev().find_map(|run| run.result.clone());
    let (provider, chosen, used, tools_on) = match &last {
        Some(result) => (
            result["provider"].as_str().unwrap_or("?").to_owned(),
            result["model"].as_str().unwrap_or("default").to_owned(),
            result["model_used"].as_str().map(String::from),
            !result["tools"].is_null(),
        ),
        None => ("?".into(), "?".into(), None, false),
    };
    let tools_on = tools_on || runs.iter().any(|run| !run.calls.is_empty());
    let policy = spec.as_ref().and_then(|spec| {
        spec.steps.iter().find_map(|step| match step {
            crate::queue::Step::Provider { policy, .. } => policy.clone(),
            _ => None,
        })
    });
    let workspace = policy
        .as_ref()
        .and_then(|path| asscode_policy::profile::Profile::load(path).ok())
        .map(|(profile, _)| profile.describe());
    let mut body = facts(&[
        ("State", task.state.clone()),
        ("Provider", provider),
        (
            "Model",
            match &used {
                Some(used) => format!("{chosen} (the CLI reported {used})"),
                None => chosen,
            },
        ),
        (
            "AssCode tools",
            if tools_on { format!("on, in {}", workspace.unwrap_or_else(|| "?".into())) } else { "off".into() },
        ),
        ("Attempts", attempts.len().to_string()),
        ("Tool calls", runs.iter().map(|run| run.calls.len()).sum::<usize>().to_string()),
        ("Last update", date(task.updated_at)),
    ]);
    if task.state == "waiting_review"
        && let Some(dir) = dirs.last()
    {
        let message = crate::checks::review_message(dir);
        let _ = write!(body, "<section class=\"card\"><h2>Verification</h2><p>{}</p></section>", escape(&message));
    }
    let notes = caveats(&runs, tools_on);
    let _ = write!(
        body,
        "<section class=\"card\"><h2>Not proven by this page</h2><ul>{}</ul></section>",
        notes.iter().map(|note| format!("<li>{}</li>", escape(note))).collect::<String>()
    );
    if let Some(result) = &last {
        let _ = write!(
            body,
            "<section class=\"card answer\"><h2>Answer</h2>{}</section>",
            markdown(result["answer"].as_str().unwrap_or(""))
        );
    }
    let _ = write!(
        body,
        "<section class=\"card\"><h2>Tool calls</h2>{}</section>",
        calls_html(&runs.iter().flat_map(|run| run.calls.clone()).collect::<Vec<_>>())
    );
    body.push_str(&changes_html(&runs));
    for dir in &dirs {
        for correction in asscode_mcp::updates::history(dir) {
            let _ = write!(
                body,
                "<section class=\"card\"><h2>Owner correction · attempt {}</h2><pre>{}</pre></section>",
                escape(&dir.file_name().unwrap_or_default().to_string_lossy()),
                escape(&correction)
            );
        }
    }
    if let Some(prompt) = spec.as_ref().and_then(|spec| {
        spec.steps.iter().find_map(|step| match step {
            crate::queue::Step::Provider { prompt, .. } => fs::read_to_string(prompt).ok(),
            _ => None,
        })
    }) {
        let _ = write!(
            body,
            "<section class=\"card\"><details><summary>The request ({} characters)</summary><pre>{}</pre></details></section>",
            prompt.chars().count(),
            escape(&prompt)
        );
    }
    let mut timeline = String::new();
    let mut after = 0;
    loop {
        let events = queue.events(after)?;
        let Some(last_event) = events.last() else { break };
        after = last_event.sequence;
        for event in events.iter().filter(|event| event.key == key) {
            let _ = write!(
                timeline,
                "<tr><td class=\"muted\">{}</td><td>{}</td><td>{}</td></tr>",
                escape(&date(event.time)),
                escape(&event.state),
                escape(&event.reason)
            );
        }
    }
    if !timeline.is_empty() {
        let _ = write!(
            body,
            "<section class=\"card\"><h2>Timeline</h2><table><tr><th>Time</th><th>State</th><th>Reason</th></tr>{timeline}</table></section>"
        );
    }
    write_page(
        store,
        &format!("job-{key}"),
        &header(&task.title, "AssCode job evidence"),
        &body,
        &runs,
        last.as_ref().and_then(|r| r["answer"].as_str()).unwrap_or_default(),
    )
}

/// The evidence page of a chat.
pub fn chat_page(store: &Path, id: &str) -> Result<PathBuf> {
    let chat = chat::load(store, id)?;
    let turns_dir = store.join("chats").join(id).join("turns");
    let mut numbers: Vec<u32> = fs::read_dir(&turns_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    numbers.sort();
    let turns: Vec<(u32, Run)> =
        numbers.iter().map(|number| (*number, read_run(&turns_dir.join(number.to_string())))).collect();
    let runs: Vec<&Run> = turns.iter().map(|(_, run)| run).collect();
    let used = turns.iter().rev().find_map(|(_, run)| run.result.as_ref()?["model_used"].as_str().map(String::from));
    let workspace = chat
        .policy
        .as_ref()
        .and_then(|path| asscode_policy::profile::Profile::load(path).ok())
        .map(|(profile, _)| profile.describe());
    let model = chat.model.clone().unwrap_or_else(|| "default".into());
    let mut body = facts(&[
        ("Provider", format!("{:?}", chat.provider)),
        (
            "Model",
            match &used {
                Some(used) => format!("{model} (the CLI reported {used})"),
                None => model,
            },
        ),
        (
            "AssCode tools",
            match &workspace {
                Some(workspace) => format!("on, in {workspace}"),
                None => "off".into(),
            },
        ),
        ("Messages", chat::messages(store, id).len().to_string()),
        ("Tool calls", runs.iter().map(|run| run.calls.len()).sum::<usize>().to_string()),
        ("Started", date(chat.created as i64)),
    ]);
    let notes = caveats(&runs, chat.policy.is_some());
    let _ = write!(
        body,
        "<section class=\"card\"><h2>Not proven by this page</h2><ul>{}</ul></section>",
        notes.iter().map(|note| format!("<li>{}</li>", escape(note))).collect::<String>()
    );
    body.push_str("<section class=\"card answer\"><h2>Conversation</h2>");
    let messages = chat::messages(store, id);
    for message in &messages {
        let who = match message.role.as_str() {
            "you" => "You",
            "steer" => "You · correction",
            "model" => "Model",
            "cut" => "Model · answer so far (cut off)",
            _ => "AssCode",
        };
        let who = if message.role == "model"
            && let Some(n) = message.turn
        {
            let (p, r, t) = chat::review::speaker(store, &chat, n);
            format!("<span tabindex=\"0\" title=\"{}\">◈ {p:?} · Agent {}</span>", escape(&t), r + 1)
        } else {
            who.to_string()
        };
        let _ = write!(
            body,
            "<h3>{who} <span class=\"muted\">{}</span></h3>{}",
            escape(&date(message.time as i64)),
            markdown(&message.text)
        );
        if message.role == "model"
            && let Some((_, run)) = turns.iter().find(|(number, _)| Some(*number) == message.turn)
            && !run.calls.is_empty()
        {
            let _ = write!(
                body,
                "<details><summary>{} tool call(s) for this answer</summary>{}</details>",
                run.calls.len(),
                calls_html(&run.calls)
            );
        }
    }
    body.push_str("</section>");
    body.push_str(&changes_html(&runs));
    let report = chat::review::snapshot(store, &chat).ok();
    let mut heading = header(&chat.title, "AssCode chat evidence");
    if let Some(r) = &report {
        let _ =
            write!(heading, "<p>Turn {} · <a href=\"asscode://evidence/{}\">Next agent</a></p>", r.turn, r.reference);
    }
    let page = write_page(
        store,
        &format!("chat-{id}"),
        &heading,
        &body,
        &runs,
        messages.iter().rev().find(|m| m.role == "model").map_or("", |m| m.text.as_str()),
    )?;
    if let Some(r) = report {
        chat::review::seal(store, r, &page)?;
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::{escape, markdown};

    #[test]
    fn model_text_can_never_become_markup() {
        let hostile =
            "Hi <script>alert(1)</script> <img src=x onerror=alert(2)> [x](javascript:alert(3)) **bold** `code`";
        let html = markdown(hostile);
        assert!(!html.contains("<script") && !html.contains("<img") && !html.contains("javascript:"), "{html}");
        assert!(html.contains("<strong>bold</strong>") && html.contains("<code>code</code>"));
        assert_eq!(escape("<a href=\"x\">&'"), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
    }
}
