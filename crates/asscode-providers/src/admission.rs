//! Fail-closed admission for cloud jobs: they may only run inside the plan's included allowance.
//!
//! With the Usage Meter installed, its helper publishes the plan limits each provider reports
//! (`$XDG_RUNTIME_DIR/usage-meter/state.json`). A job is admitted only when that reading is fresh, usage credits /
//! extra usage are off (Claude), the plan limit has not been reached (ChatGPT) and every window still has the
//! configured share left. Model-scoped limits (for example a weekly limit of its own for one Claude model) count
//! too. While a Claude job runs, the CLI's own rate-limit events are checked as well (see `claude` in lib.rs).
use crate::{Config, Provider};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime},
};

const FRESH_SECS: f64 = 15.0 * 60.0;
/// AssCode's own Usage Meter writer: the helper with plan limits on, started at login (packaging/).
/// Named `asscode-usage-meter.service` up to 1.0.26; renamed so it is not mistaken for a leftover.
pub const METER_SERVICE: &str = "mesmer-meter.service";

pub fn meter_state() -> Option<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR")?;
    let path = PathBuf::from(runtime).join("usage-meter/state.json");
    path.is_file().then_some(path)
}

fn read_state() -> Option<Value> {
    meter_state().and_then(|path| fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// True when the helper writing the state queries plan limits and has reported at least one.
fn publishing_limits(state: &Value) -> bool {
    state["live_limits"] == true && state["ai"]["limits"]["tools"].as_array().is_some_and(|tools| !tools.is_empty())
}

/// When no helper publishes plan limits (no Usage Meter running, or only a widget with them switched off), start
/// AssCode's Usage Meter service and wait up to 30 s for its first answer. A widget's helper without plan limits
/// hands the state file over to it. Does nothing when the service is not installed.
pub fn ensure_meter() {
    if read_state().is_some_and(|state| publishing_limits(&state)) {
        return;
    }
    let started = Command::new("systemctl")
        .args(["--user", "start", METER_SERVICE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !started {
        return;
    }
    for _ in 0..60 {
        thread::sleep(Duration::from_millis(500));
        if read_state().is_some_and(|state| publishing_limits(&state)) {
            return;
        }
    }
}

/// A new plan-limit reading asked of the Usage Meter (AssCode opened, or Refresh was pressed).
pub struct Recheck {
    asked: f64,
    saved: bool,
}

/// How long a recheck is followed: the meter's query, and its own retry a minute after a failed one.
const RECHECK_SECS: f64 = 90.0;

/// Ask the Usage Meter to query the plan limits now instead of at its next interval. The current good Claude reading
/// is saved first: a query that fails discards it, and it is what `fallback` needs then. Never blocks.
pub fn recheck() -> Recheck {
    let _ = admit_quietly(Provider::Claude);
    if let Some(state) = meter_state() {
        request_reading(&state);
    }
    Recheck { asked: unix_now(), saved: false }
}

/// The helper looks for this file beside its state, removes it and queries at once.
fn request_reading(state: &Path) {
    let _ = fs::write(state.with_file_name("refresh"), "");
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

impl Recheck {
    /// Save the new Claude reading once it is there. False when there is nothing left to wait for.
    pub fn follow(&mut self) -> bool {
        if !self.saved && read_state().is_some_and(|state| answered(&state, self.asked)) {
            self.saved = true;
            let _ = admit_quietly(Provider::Claude);
        }
        (0.0..RECHECK_SECS).contains(&(unix_now() - self.asked))
    }
}

/// True when the state holds a Claude reading taken after `asked`.
fn answered(state: &Value, asked: f64) -> bool {
    claude_entries(state)
        .iter()
        .any(|entry| entry["key"] == "claude" && entry["updated"].as_f64().is_some_and(|updated| updated >= asked))
}

pub fn admit(config: &Config, provider: Provider, model: Option<&str>) -> Result<()> {
    ensure!(!config.local_only || provider == Provider::Ollama, "Hosted clients disabled by the local-only profile");
    if provider == Provider::Ollama || config.admission == "none" {
        return Ok(());
    }
    ensure_meter();
    let Some(path) = meter_state() else {
        ensure!(
            config.admission != "usage-meter",
            "admission requires the Usage Meter's plan-limit readings, and none are available; nothing was sent"
        );
        return Ok(());
    };
    let state: Option<Value> = fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs_f64();
    verdict(state.as_ref(), now, config.min_remaining_percent, provider, model)
}

/// The verdict `admit` would give right now with the saved configuration, without starting the Usage Meter (for
/// display; never blocks).
pub fn admit_quietly(provider: Provider) -> Result<()> {
    may_run(provider, None)
}

/// `admit_quietly` for one model, which can have a limit of its own.
pub fn may_run(provider: Provider, model: Option<&str>) -> Result<()> {
    let config = Config::load()?;
    ensure!(!config.local_only || provider == Provider::Ollama, "Hosted clients disabled by the local-only profile");
    if provider == Provider::Ollama || config.admission == "none" {
        return Ok(());
    }
    let state = read_state();
    if state.is_none() && config.admission != "usage-meter" {
        return Ok(());
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs_f64();
    verdict(state.as_ref(), now, config.min_remaining_percent, provider, model)
}

/// How long the last good Claude reading may stand in for an unreadable Usage Meter.
const FALLBACK_SECS: f64 = 6.0 * 3600.0;

/// The last fresh Claude reading that passed admission (`$XDG_DATA_HOME/asscode/last-claude-limits.json`).
fn last_good_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| crate::config::home().map(|home| home.join(".local/share")))?;
    Some(base.join("asscode/last-claude-limits.json"))
}

fn claude_entries(state: &Value) -> Vec<Value> {
    let tools = state["ai"]["limits"]["tools"].as_array().into_iter().flatten();
    tools
        .filter(|tool| tool["key"].as_str().is_some_and(|key| key == "claude" || key.starts_with("claude_")))
        .cloned()
        .collect()
}

fn remember(state: &Value) {
    let Some(path) = last_good_path() else { return };
    let saved = serde_json::json!({"ai": {"limits": {"tools": claude_entries(state)}}});
    let Some(dir) = path.parent() else { return };
    let temp = dir.join(".last-claude-limits.json.tmp");
    let written = fs::create_dir_all(dir).is_ok()
        && fs::write(&temp, saved.to_string()).is_ok()
        && fs::set_permissions(&temp, std::os::unix::fs::PermissionsExt::from_mode(0o600)).is_ok();
    if !written || fs::rename(&temp, &path).is_err() {
        let _ = fs::remove_file(&temp);
    }
}

fn last_good() -> Option<Value> {
    last_good_path().and_then(|path| fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// True when a Claude entry carries a current answer: no error, not stale, fresh and with windows.
fn usable(entry: &Value, now: f64) -> bool {
    let updated = entry["updated"].as_f64().unwrap_or(-1.0);
    entry["error"].is_null()
        && entry["stale"] != true
        && (0.0..=FRESH_SECS).contains(&(now - updated))
        && entry["windows"].as_array().is_some_and(|windows| !windows.is_empty())
}

/// The strict verdict, with one fallback for Claude: when the Usage Meter cannot give a current reading (helper
/// down, `/usage` failing, the moment a window rolls over), the last good reading may admit the job for up to
/// `FALLBACK_SECS` if it confirmed extra usage off and every window still had the reserve left or has reset since.
/// With extra usage off the provider stops at the plan limit, so nothing can be billed; while the job runs, the
/// CLI's own rate-limit events are still checked. A current reading that refuses (a window used up, extra usage
/// on) is never overridden.
fn verdict(state: Option<&Value>, now: f64, min_remaining: f64, provider: Provider, model: Option<&str>) -> Result<()> {
    let strict = match state {
        Some(state) => admit_reading(state, now, min_remaining, provider, model),
        None => Err(anyhow::anyhow!("no Usage Meter reading is available; nothing was sent")),
    };
    if provider != Provider::Claude {
        return strict;
    }
    let live = state.map(claude_entries).unwrap_or_default();
    let relevant = |entry: &&Value| {
        let name = entry["key"].as_str().unwrap_or_default().trim_start_matches("claude_");
        entry["key"] == "claude" || model.unwrap_or("default").to_ascii_lowercase().contains(name)
    };
    match strict {
        Ok(()) => {
            if live.iter().filter(relevant).all(|entry| usable(entry, now)) {
                remember(state.unwrap_or(&Value::Null));
            }
            Ok(())
        }
        Err(error) => {
            let unreadable = !live.iter().any(|entry| entry["key"] == "claude")
                || live.iter().filter(relevant).any(|entry| !usable(entry, now));
            if !unreadable || live.iter().any(|entry| entry["credits_enabled"] == true) {
                return Err(error);
            }
            let last = last_good().with_context(|| format!("{error:#} (no earlier good reading to fall back on)"))?;
            fallback(&last, now, min_remaining, model)
                .map_err(|why| error.context(format!("fallback refused: {why:#}")))
        }
    }
}

/// Admission on the last good Claude reading alone (see `verdict`).
fn fallback(last: &Value, now: f64, min_remaining: f64, model: Option<&str>) -> Result<()> {
    let tools = claude_entries(last);
    let general =
        tools.iter().find(|tool| tool["key"] == "claude").context("the last good reading has no Claude entry")?;
    ensure!(general["credits_enabled"] == false, "the last good reading did not confirm extra usage off");
    let model = model.unwrap_or("default").to_ascii_lowercase();
    for tool in &tools {
        let name = tool["key"].as_str().unwrap_or_default().trim_start_matches("claude_");
        if tool["key"] != "claude" && !model.contains(name) {
            continue;
        }
        let updated = tool["updated"].as_f64().unwrap_or(-1.0);
        ensure!(
            updated <= now && now - updated <= FALLBACK_SECS,
            "the last good {} reading is older than {} hours",
            tool["name"].as_str().unwrap_or("Claude"),
            FALLBACK_SECS / 3600.0
        );
        let windows = tool["windows"].as_array().filter(|windows| !windows.is_empty());
        for window in windows.context("the last good reading has no plan windows")? {
            if window["resets_at"].as_f64().is_some_and(|at| at <= now) {
                continue; // that window has started over since the reading
            }
            let remaining = window["remaining"].as_f64().context("plan window without a remaining share")?;
            ensure!(
                remaining > 0.0 && remaining >= min_remaining,
                "{} {} window had {remaining:.1}% left at the last good reading",
                tool["name"].as_str().unwrap_or("Claude"),
                window["label"].as_str().unwrap_or("plan")
            );
        }
    }
    Ok(())
}

/// The plan with the most left of those that may run a job now, under the same reserve as any other job, and how much
/// that is (None when no reading is available and jobs are admitted without one). A plan counts as much as its
/// tightest window.
pub fn most_left(providers: &[Provider]) -> Result<(Provider, Option<f64>)> {
    ensure!(!providers.is_empty(), "neither Claude nor Codex is signed in and ready (see Settings)");
    let state = read_state();
    choose(
        providers
            .iter()
            .map(|provider| (*provider, admit_quietly(*provider).map(|()| left(state.as_ref(), *provider)))),
    )
}

fn left(state: Option<&Value>, provider: Provider) -> Option<f64> {
    let key = if provider == Provider::Claude { "claude" } else { "codex" };
    let tool = state?["ai"]["limits"]["tools"].as_array()?.iter().find(|tool| tool["key"] == key)?;
    tool["windows"].as_array()?.iter().filter_map(|window| window["remaining"].as_f64()).reduce(f64::min)
}

fn choose(plans: impl Iterator<Item = (Provider, Result<Option<f64>>)>) -> Result<(Provider, Option<f64>)> {
    let (mut best, mut refused): (Option<(Provider, Option<f64>)>, Vec<String>) = (None, vec![]);
    for (provider, verdict) in plans {
        match verdict {
            Ok(left) if best.is_none_or(|(_, most)| left > most) => best = Some((provider, left)),
            Ok(_) => {}
            Err(error) => refused.push(format!("{error:#}")),
        }
    }
    best.with_context(|| refused.join("; "))
}

/// The admission verdict for one Usage Meter reading.
fn admit_reading(
    state: &Value,
    now: f64,
    min_remaining_percent: f64,
    provider: Provider,
    model: Option<&str>,
) -> Result<()> {
    let tools = state["ai"]["limits"]["tools"].as_array().context("the Usage Meter has no plan-limit readings")?;
    let key = match provider {
        Provider::Claude => "claude",
        Provider::OpenAi => "codex",
        Provider::Ollama => unreachable!(),
    };
    let entry = tools.iter().find(|tool| tool["key"] == key).with_context(|| {
        let why = state["ai"]["limits"]["why"].as_str().unwrap_or_default();
        let hint = if state["live_limits"] == true {
            String::new()
        } else {
            format!(" (the running Usage Meter does not query plan limits; start {METER_SERVICE})")
        };
        format!("the Usage Meter has no {} plan-limit reading{hint}; nothing was sent. {why}", provider.label())
    })?;
    check(entry, provider.label(), now, min_remaining_percent)?;
    if provider == Provider::Claude {
        match entry["credits_enabled"].as_bool() {
            Some(false) => {}
            Some(true) => bail!(
                "usage credits / extra usage are switched on for this Claude account, so a job could be billed; turn them off first"
            ),
            None => bail!("the Usage Meter does not say whether extra usage is off for Claude; nothing was sent"),
        }
        // A model with a limit of its own (e.g. "Claude Fable"): its window must have room as well.
        let model = model.unwrap_or("default").to_ascii_lowercase();
        for scoped in tools.iter().filter(|tool| tool["key"].as_str().is_some_and(|key| key.starts_with("claude_"))) {
            let name = scoped["key"].as_str().unwrap_or_default().trim_start_matches("claude_");
            if model.contains(name) {
                check(scoped, scoped["name"].as_str().unwrap_or(name), now, min_remaining_percent)?;
            }
        }
    } else if let Some(reached) = entry["reached"].as_str() {
        bail!("the ChatGPT plan limit has been reached ({reached})");
    }
    Ok(())
}

fn check(entry: &Value, name: &str, now: f64, min_remaining: f64) -> Result<()> {
    if let Some(error) = entry["error"].as_str() {
        bail!("{name} plan limits are unavailable ({error}); nothing was sent");
    }
    ensure!(entry["stale"] != true, "the {name} plan-limit reading is stale; nothing was sent");
    let updated = entry["updated"].as_f64().unwrap_or(0.0);
    ensure!(updated <= now, "{name} reading is dated in the future");
    ensure!(now - updated <= FRESH_SECS, "the {name} plan-limit reading is older than 15 minutes; nothing was sent");
    let windows = entry["windows"].as_array().filter(|windows| !windows.is_empty());
    let windows = windows.with_context(|| format!("no {name} plan windows were reported; nothing was sent"))?;
    for window in windows {
        let remaining = window["remaining"].as_f64().context("plan window without a remaining share")?;
        ensure!(
            remaining > 0.0 && remaining <= 100.0 && remaining >= min_remaining,
            "{name} {} window has {remaining:.1}% left (needs {min_remaining}%); nothing was sent",
            window["label"].as_str().unwrap_or("plan")
        );
    }
    Ok(())
}

/// One plan-limit bar: `remaining` is the share left in percent, `None` when no figure is available.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meter {
    /// Whose plan it is; None for a line about the Usage Meter itself.
    pub provider: Option<Provider>,
    pub name: String,
    pub window: String,
    pub remaining: Option<f64>,
    pub note: String,
}

fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| c.is_alphanumeric() || " ·()-.,%:'".contains(*c)).take(max).collect()
}

fn until(resets: Option<f64>, now: f64) -> String {
    let Some(left) = resets.map(|at| at - now).filter(|left| *left > 0.0) else {
        return String::new();
    };
    let minutes = (left / 60.0).round() as u64;
    match minutes {
        m if m >= 48 * 60 => format!("resets in {} d", m / 1440),
        m if m >= 60 => format!("resets in {} h {} min", m / 60, m % 60),
        m => format!("resets in {m} min"),
    }
}

/// The plan-limit bars for every provider the Usage Meter reports, for AssCode's own window.
pub fn meters() -> Vec<Meter> {
    if Config::load().is_ok_and(|c| c.local_only) {
        return vec![];
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    match read_state() {
        Some(state) => meters_from(&state, now),
        None => vec![Meter {
            name: "Plan limits".into(),
            note: format!("Usage Meter not running (start {METER_SERVICE})"),
            ..Meter::default()
        }],
    }
}

fn meters_from(state: &Value, now: f64) -> Vec<Meter> {
    let mut rows = Vec::new();
    for tool in state["ai"]["limits"]["tools"].as_array().into_iter().flatten() {
        let provider = match tool["key"].as_str().unwrap_or_default().split('_').next() {
            Some("claude") => Some(Provider::Claude),
            Some("codex") => Some(Provider::OpenAi),
            _ => None,
        };
        let name = clean(tool["name"].as_str().or(tool["key"].as_str()).unwrap_or("Plan"), 32);
        let fresh = (0.0..=FRESH_SECS).contains(&(now - tool["updated"].as_f64().unwrap_or_default()));
        let windows: Vec<&Value> = tool["windows"].as_array().into_iter().flatten().collect();
        if windows.is_empty() {
            let why = tool["error"].as_str().or(tool["unavailable"].as_str()).unwrap_or("no figure reported");
            rows.push(Meter { provider, name, window: "limit".into(), remaining: None, note: clean(why, 80) });
            continue;
        }
        for window in windows {
            let remaining = window["remaining"].as_f64().filter(|n| (0.0..=100.0).contains(n));
            let mut note = until(window["resets_at"].as_f64(), now);
            if tool["stale"] == true || !fresh {
                note = format!("stale reading{}{note}", if note.is_empty() { "" } else { " · " });
            }
            rows.push(Meter {
                provider,
                name: name.clone(),
                window: clean(window["label"].as_str().unwrap_or("plan"), 24),
                remaining,
                note,
            });
        }
    }
    if rows.is_empty() {
        let why = state["ai"]["limits"]["why"].as_str().unwrap_or("no plan limits reported yet");
        let note =
            if state["live_limits"] == true { clean(why, 120) } else { format!("not queried (start {METER_SERVICE})") };
        rows.push(Meter { name: "Plan limits".into(), note, ..Meter::default() });
    }
    rows
}

/// Only the plans of providers that are signed in here. With none, there is nothing to measure.
pub fn meters_for(meters: &[Meter], signed_in: &[Provider]) -> Vec<Meter> {
    let hosted = signed_in.iter().any(|provider| *provider != Provider::Ollama);
    let wanted = |meter: &&Meter| meter.provider.map_or(hosted, |provider| signed_in.contains(&provider));
    meters.iter().filter(wanted).cloned().collect()
}

#[test]
fn meters_only_show_for_providers_that_are_signed_in() {
    let meter = |provider| Meter { provider, ..Meter::default() };
    let all = [meter(Some(Provider::Claude)), meter(Some(Provider::OpenAi)), meter(None)];
    assert_eq!(meters_for(&all, &[Provider::Claude, Provider::Ollama]), [all[0].clone(), all[2].clone()]);
    assert_eq!(meters_for(&all, &[Provider::Claude, Provider::OpenAi]), all);
    assert!(meters_for(&all, &[]).is_empty() && meters_for(&all, &[Provider::Ollama]).is_empty());
}

#[test]
fn meters_name_each_window_and_explain_missing_limits() {
    let state = serde_json::json!({"live_limits": true, "ai": {"limits": {"tools": [
        {"key": "claude", "name": "Claude", "updated": 100, "windows": [
            {"label": "5 h", "remaining": 94.0, "resets_at": 100.0 + 3.0 * 3600.0},
            {"label": "Week", "remaining": 40.0, "resets_at": null}]},
        {"key": "claude_fable", "name": "Claude Fable", "updated": 100, "windows": [], "error": "unavailable"}]}}});
    let rows = meters_from(&state, 100.0);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.provider == Some(Provider::Claude)));
    assert_eq!(rows[0].remaining, Some(94.0));
    assert_eq!(rows[0].note, "resets in 3 h 0 min");
    assert_eq!(rows[2].remaining, None);
    let off = serde_json::json!({"live_limits": false, "ai": {"limits": {"tools": [], "why": "x"}}});
    assert!(meters_from(&off, 0.0)[0].note.contains(METER_SERVICE));
    assert!(meters_from(&state, 100.0 + 2.0 * FRESH_SECS)[0].note.starts_with("stale"));
}

/// Display only validated numeric readings. Do not forward arbitrary meter text to the model.
pub fn usage(provider: Provider, model: Option<&str>) -> String {
    if provider == Provider::Ollama {
        return "Ollama · routing checked at dispatch · no hosted meter reading".into();
    }
    let Some(state) =
        meter_state().and_then(|p| fs::read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return "Usage Meter unavailable".into();
    };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    display(&state, now, provider, model)
}
fn display(state: &Value, now: f64, provider: Provider, model: Option<&str>) -> String {
    let key = if provider == Provider::Claude { "claude" } else { "codex" };
    let mut rows = Vec::new();
    for tool in state["ai"]["limits"]["tools"].as_array().into_iter().flatten() {
        let id = tool["key"].as_str().unwrap_or_default();
        if id != key
            && !(provider == Provider::Claude
                && id.strip_prefix("claude_").is_some_and(|name| model.is_none_or(|m| m.to_lowercase().contains(name))))
        {
            continue;
        }
        if tool["stale"] == true
            || tool["error"].is_string()
            || !(0.0..=FRESH_SECS).contains(&(now - tool["updated"].as_f64().unwrap_or_default()))
        {
            rows.push(format!("{id} unavailable or stale"));
            continue;
        }
        for w in tool["windows"].as_array().into_iter().flatten() {
            if let Some(n) = w["remaining"].as_f64().filter(|n| (0.0..=100.0).contains(n)) {
                let label: String = w["label"]
                    .as_str()
                    .unwrap_or("plan")
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
                    .take(24)
                    .collect();
                rows.push(format!("{id} {label} · {n:.1}% left"));
            }
        }
    }
    if rows.is_empty() { "Usage unavailable".into() } else { rows.join(" | ") }
}
#[test]
fn changing_window_stops_at_reserve() {
    let mut state =
        serde_json::json!({"ai":{"limits":{"tools":[{"key":"codex","updated":100,"windows":[{"remaining":23}]}]}}});
    assert!(admit_reading(&state, 99., 5., Provider::OpenAi, None).is_err());
    assert!(display(&state, 101., Provider::OpenAi, None).contains("23.0%"));
    assert!(admit_reading(&state, 101., 5., Provider::OpenAi, None).is_ok());
    state["ai"]["limits"]["tools"][0]["windows"][0]["remaining"] = 0.into();
    assert!(admit_reading(&state, 101., 0., Provider::OpenAi, None).is_err());
    assert!(!display(&state, 1200., Provider::OpenAi, None).contains('%'));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(updated: f64, remaining: f64) -> Value {
        json!({"key":"claude","updated":updated,"credits_enabled":false,"windows":[{"label":"5 h","remaining":remaining}]})
    }

    #[test]
    fn the_plan_with_the_most_left_is_chosen_under_the_normal_reserve() {
        let state = |claude: f64, codex: f64| {
            json!({"live_limits":true,"ai":{"limits":{"tools":[
                {"key":"claude","credits_enabled":false,"updated":9999,"windows":[{"label":"Week","remaining":claude},{"label":"5 h","remaining":90}]},
                {"key":"codex","updated":9999,"windows":[{"label":"Week","remaining":codex}]}
            ]}}})
        };
        let pick = |claude, codex| {
            let state = state(claude, codex);
            choose(
                [Provider::Claude, Provider::OpenAi]
                    .map(|provider| {
                        (
                            provider,
                            admit_reading(&state, 10000., 5., provider, None).map(|()| left(Some(&state), provider)),
                        )
                    })
                    .into_iter(),
            )
        };
        assert_eq!(pick(40., 30.).unwrap(), (Provider::Claude, Some(40.)), "no 50% rule");
        assert_eq!(pick(12., 30.).unwrap(), (Provider::OpenAi, Some(30.)));
        assert_eq!(pick(95., 91.).unwrap(), (Provider::OpenAi, Some(91.)), "the tightest window counts");
        assert_eq!(pick(4., 6.).unwrap(), (Provider::OpenAi, Some(6.)), "a plan below the reserve is left alone");
        let reason = pick(4., 3.).unwrap_err().to_string();
        assert!(reason.contains("Claude") && reason.contains("3.0% left"), "{reason}");
        assert_eq!(choose([(Provider::OpenAi, Ok(None))].into_iter()).unwrap(), (Provider::OpenAi, None));
    }

    #[test]
    fn pretend_tool_calls_are_recognised() {
        assert!(crate::pretend_tool_calls(
            "I'll look.\n<invoke name=\"Bash\">\n<parameter name=\"command\">ls</parameter>"
        ));
        assert!(!crate::pretend_tool_calls("Summary\n- plan the suite\n- run step 0 first"));
    }

    #[test]
    fn a_model_with_its_own_limit_is_refused_only_when_that_limit_is_used_up() {
        let now = 10_000.0;
        let state = json!({"ai":{"limits":{"tools":[
            entry(now - 60.0, 70.0),
            {"key":"claude_fable","name":"Claude Fable","updated":now - 60.0,"windows":[{"label":"Week","remaining":0.0}]}]}}});
        let fable = admit_reading(&state, now, 5.0, Provider::Claude, Some("fable")).unwrap_err().to_string();
        assert!(fable.contains("Claude Fable") && fable.contains("0.0% left"), "{fable}");
        assert!(admit_reading(&state, now, 5.0, Provider::Claude, Some("claude-fable-5-2")).is_err());
        for other in [Some("opus"), Some("sonnet"), None] {
            assert!(admit_reading(&state, now, 5.0, Provider::Claude, other).is_ok(), "{other:?}");
        }
    }

    #[test]
    fn an_unreadable_meter_falls_back_only_on_a_safe_last_reading() {
        let now = 100_000.0;
        let last = |age: f64, remaining: f64, credits: bool| {
            json!({"ai":{"limits":{"tools":[{"key":"claude","name":"Claude","updated":now - age,"credits_enabled":credits,
                "windows":[{"label":"5 h","remaining":remaining,"resets_at":now + 600.0}]}]}}})
        };
        assert!(fallback(&last(3600.0, 50.0, false), now, 5.0, None).is_ok());
        assert!(fallback(&last(3600.0, 50.0, true), now, 5.0, None).is_err(), "extra usage on");
        assert!(fallback(&last(7.0 * 3600.0, 50.0, false), now, 5.0, None).is_err(), "too old");
        assert!(fallback(&last(3600.0, 3.0, false), now, 5.0, None).is_err(), "below the reserve");
        let mut rolled = last(3600.0, 0.0, false);
        rolled["ai"]["limits"]["tools"][0]["windows"][0]["resets_at"] = json!(now - 1.0);
        assert!(fallback(&rolled, now, 5.0, None).is_ok(), "the used-up window has reset since");
        // A model with its own limit needs its own recent reading.
        assert!(fallback(&last(60.0, 50.0, false), now, 5.0, Some("claude-fable-5-2")).is_ok());
        let mut fable = last(60.0, 50.0, false);
        fable["ai"]["limits"]["tools"].as_array_mut().unwrap().push(json!({"key":"claude_fable","name":"Claude Fable",
            "updated":now - 60.0,"windows":[{"label":"Week","remaining":0.0,"resets_at":now + 9000.0}]}));
        assert!(fallback(&fable, now, 5.0, Some("claude-fable-5-2")).is_err());
        assert!(fallback(&fable, now, 5.0, Some("opus")).is_ok());
    }

    #[test]
    fn a_recheck_asks_the_meter_and_waits_for_a_newer_reading() {
        let dir = env::temp_dir().join(format!("asscode-recheck-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        request_reading(&dir.join("state.json"));
        assert!(dir.join("refresh").is_file(), "the file the Usage Meter's helper looks for");
        fs::remove_dir_all(&dir).unwrap();

        let state = |tool: Value| json!({"ai":{"limits":{"tools":[tool]}}});
        assert!(!answered(&state(entry(99.0, 50.0)), 100.0), "the reading from before");
        assert!(answered(&state(entry(101.0, 50.0)), 100.0));
        assert!(!answered(&state(json!({"key":"claude","windows":[],"error":"ValueError"})), 100.0));
        assert!(!answered(&state(json!({"key":"codex","updated":101,"windows":[]})), 100.0));
    }

    #[test]
    fn a_current_refusal_is_never_overridden() {
        let now = 100_000.0;
        let fresh = |remaining: f64, credits: bool| {
            json!({"ai":{"limits":{"tools":[{"key":"claude","updated":now - 10.0,"credits_enabled":credits,
                "windows":[{"label":"5 h","remaining":remaining}]}]}}})
        };
        let errored = json!({"ai":{"limits":{"tools":[{"key":"claude","windows":[],"error":"Claude Code /usage unavailable (ValueError)"}]}}});
        for live in [fresh(2.0, false), fresh(80.0, true)] {
            let reading = claude_entries(&live);
            assert!(reading.iter().all(|entry| usable(entry, now)), "a current answer is not a fallback case");
        }
        assert!(!usable(&claude_entries(&errored)[0], now));
        let stale = json!({"key":"claude","updated":now - 2000.0,"windows":[{"remaining":50}]});
        assert!(!usable(&stale, now));
    }

    /// The owner's live Usage Meter reading (prints the verdicts; nothing is sent anywhere).
    #[test]
    #[ignore = "reads the owner's live Usage Meter state"]
    fn live_verdicts() {
        for model in [None, Some("fable"), Some("opus"), Some("sonnet"), Some("haiku")] {
            let verdict = admit(&Config::load().unwrap(), Provider::Claude, model);
            eprintln!(
                "LIVE {model:?}: {}",
                verdict.map(|()| "admitted".to_owned()).unwrap_or_else(|error| format!("{error:#}"))
            );
        }
    }

    #[test]
    fn windows_freshness_and_errors() {
        let now = 10_000.0;
        assert!(check(&entry(now - 60.0, 50.0), "Claude", now, 5.0).is_ok());
        assert!(check(&entry(now - 60.0, 4.0), "Claude", now, 5.0).is_err());
        assert!(check(&entry(now - 3600.0, 50.0), "Claude", now, 5.0).is_err());
        assert!(check(&json!({"updated":now,"windows":[]}), "Claude", now, 5.0).is_err());
        assert!(check(&json!({"updated":now,"stale":true,"windows":[{"remaining":90}]}), "Claude", now, 5.0).is_err());
        assert!(check(&json!({"error":"offline"}), "Claude", now, 5.0).is_err());
    }
}
