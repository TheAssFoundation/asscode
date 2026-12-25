//! Making sure a provider may be used, at the moment the owner first uses it.
//!
//! Two things must be proven for this very build of AssCode: that its tools keep their limits (`asscode_mcp::qualify`),
//! and that this version of the Claude or Codex CLI keeps its own tools off and works through AssCode's (`probe`).
//! Installing proves nothing: package managers run install scripts without network and before anyone is signed in. So
//! the first message or job for a provider starts the check, only for that provider, and then goes ahead by itself.
//! The result holds until AssCode or that CLI changes.
use crate::{Provider, Stop, asscode_exe, cli_version, process};
use anyhow::{Context, Result};
use asscode_mcp::qualify::{self, CliReport, Record};
use std::{
    fs::{self, OpenOptions},
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// In a chat's turn or a job's attempt folder while the check runs: a line for the owner.
pub const CHECKING: &str = "checking.txt";
/// The whole check, at most. It normally takes one to two minutes.
const LIMIT: Duration = Duration::from_secs(8 * 60);
/// A failed check is tried again when the provider is next used after this long.
const RETRY_SECS: u64 = 60 * 60;
const RETRY_TOOLS_SECS: u64 = 24 * 60 * 60;

/// What has to be done before a provider may be used.
#[derive(Debug, PartialEq, Eq)]
enum Need {
    Nothing,
    Check,
    /// The check ran and found something; not again yet.
    Refuse(String),
}

fn since(time: u64) -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_secs()).saturating_sub(time)
}

/// `binary` is the SHA-256 of the running build. A record of another build says nothing, however well it did.
fn need(record: &Record, provider: Provider, version: &str, binary: &str, with_tools: bool) -> Need {
    if with_tools {
        let clean = record.protocol.passed && record.tools.values().all(|report| report.passed);
        if record.binary != binary || (!clean && since(record.time) > RETRY_TOOLS_SECS) {
            return Need::Check;
        }
    }
    if provider == Provider::Ollama {
        return Need::Nothing;
    }
    let Some(report) = record.clis.get(provider.id()).filter(|report| {
        // A CLI result only counts for the asscode build and the CLI version it was proven with.
        report.binary == binary && report.version == version
    }) else {
        return Need::Check;
    };
    if report.passed && (!with_tools || report.tools.values().any(|works| *works)) {
        return Need::Nothing;
    }
    if since(report.time) > RETRY_SECS {
        return Need::Check;
    }
    Need::Refuse(format!(
        "{} {version} did not pass AssCode's safety check, so it is not used: {}. AssCode checks it again in an hour, \
         or when you update it",
        provider.label(),
        why(report)
    ))
}

fn why(report: &CliReport) -> String {
    let failed = report.checks.iter().find(|check| !check.passed);
    failed.map_or_else(
        || "AssCode's tools did not work through it".into(),
        |check| format!("{} ({})", check.name, check.detail.chars().take(200).collect::<String>()),
    )
}

fn current(provider: Provider, with_tools: bool) -> Result<Need> {
    let version = if provider == Provider::Ollama { String::new() } else { cli_version(provider)? };
    let exe = asscode_exe().context("the asscode command, which serves the tools, is not installed")?;
    let binary = qualify::digest(&exe)?;
    Ok(need(&qualify::load().unwrap_or_default(), provider, &version, &binary, with_tools))
}

/// Why the owner has to do something before this provider can be used (install it or sign in), or None. Local and
/// quick; asks the CLI itself.
pub fn sign_in_needed(provider: Provider) -> Option<String> {
    let (name, package) = match provider {
        Provider::Claude => ("claude", "Claude Code is not installed. On Arch and CachyOS: paru -S claude-code"),
        Provider::OpenAi => ("codex", "Codex is not installed. On Arch and CachyOS: sudo pacman -S openai-codex"),
        Provider::Ollama => return None,
    };
    if process::find(name).is_none() {
        return Some(package.into());
    }
    let status = if provider == Provider::Claude { crate::claude_login_status() } else { crate::codex_login_status() };
    status.err().map(|error| format!("{error:#}"))
}

/// Whether the provider's server can be reached, within a few seconds (a CLI without network keeps trying for minutes).
pub(crate) fn reachable(provider: Provider) -> Result<()> {
    let host = match provider {
        Provider::Claude => "api.anthropic.com",
        Provider::OpenAi => "chatgpt.com",
        Provider::Ollama => return Ok(()),
    };
    // Behind a proxy a direct connection proves nothing.
    if ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"].iter().any(|key| std::env::var_os(key).is_some()) {
        return Ok(());
    }
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let found = (host, 443).to_socket_addrs().is_ok_and(|mut addresses| {
            addresses.any(|address| TcpStream::connect_timeout(&address, Duration::from_secs(4)).is_ok())
        });
        let _ = send.send(found);
    });
    anyhow::ensure!(
        receive.recv_timeout(Duration::from_secs(12)).unwrap_or(false),
        "{host} cannot be reached; check your internet connection"
    );
    Ok(())
}

/// Let the provider be used, checking it first when this build or this CLI version is new. `dir` is the turn's or
/// attempt's folder, where the owner sees that a check is running.
pub fn ensure_ready(provider: Provider, with_tools: bool, dir: &Path) -> std::result::Result<(), Stop> {
    let blocked = |error: anyhow::Error| Stop::Blocked(format!("{error:#}"));
    if provider == Provider::Ollama && !with_tools {
        return Ok(());
    }
    if let Some(reason) = sign_in_needed(provider) {
        return Err(Stop::Blocked(format!("{reason}. Then send it again")));
    }
    match current(provider, with_tools).map_err(blocked)? {
        Need::Nothing => return Ok(()),
        Need::Refuse(reason) => return Err(Stop::Blocked(reason)),
        Need::Check => {}
    }
    reachable(provider).map_err(blocked)?;
    let notice = dir.join(CHECKING);
    let what = if provider == Provider::Ollama { "AssCode's tools" } else { provider.label() };
    let _ = fs::write(
        &notice,
        format!(
            "First use of {what} with this version: running a quick safety check. It takes a minute or two, then your \
             message goes ahead by itself."
        ),
    );
    struct Done<'a>(&'a Path);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0);
        }
    }
    let _done = Done(&notice);
    let outcome = check(provider, with_tools).map_err(blocked)?;
    match current(provider, with_tools).map_err(blocked)? {
        Need::Nothing => Ok(()),
        Need::Refuse(reason) => Err(Stop::Blocked(reason)),
        Need::Check => Err(Stop::Blocked(format!(
            "{what} could not be checked yet: {}. Send it again to retry",
            outcome.unwrap_or_else(|| "the check did not finish".into())
        ))),
    }
}

/// Run `asscode qualify` for one provider, one at a time across chats and jobs. Returns why it proved nothing, if so.
fn check(provider: Provider, with_tools: bool) -> Result<Option<String>> {
    let exe = asscode_exe().context("the asscode command is not installed")?;
    let record = qualify::record_path().context("no data folder")?;
    fs::create_dir_all(record.parent().context("no data folder")?)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(record.with_extension("lock"))?;
    lock.lock()?;
    // Another chat or job may have done it while this one waited.
    if current(provider, with_tools)? != Need::Check {
        return Ok(None);
    }
    let mut command = Command::new(exe);
    command.args(["qualify", "--json", "--for", provider.id()]);
    let output = tempfile::tempfile()?;
    command.stdin(Stdio::null()).stdout(output.try_clone()?).stderr(Stdio::null());
    let mut child = asscode_sandbox::spawn::spawn(&mut command).context("the check")?;
    let started = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > LIMIT {
            process::stop(&mut child);
            return Ok(Some(format!("it was stopped after {} minutes", LIMIT.as_secs() / 60)));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut text = String::new();
    let mut output = output;
    std::io::Seek::rewind(&mut output)?;
    std::io::Read::read_to_string(&mut output, &mut text)?;
    let summary: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    Ok(summary["clis"][provider.id()]["error"].as_str().map(String::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use asscode_mcp::qualify::{Case, ToolReport};

    fn record() -> Record {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let cli = CliReport {
            version: "2.1".into(),
            binary: "this".into(),
            passed: true,
            tools: [("bash".to_owned(), true)].into(),
            time: now,
            ..Default::default()
        };
        Record {
            binary: "this".into(),
            time: now,
            protocol: ToolReport { passed: true, cases: vec![] },
            tools: [("bash".to_owned(), ToolReport { passed: true, cases: vec![] })].into(),
            clis: [("claude".to_owned(), cli)].into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_check_runs_once_and_again_only_when_something_changed() {
        let good = record();
        let claude =
            |record: &Record, version: &str, binary: &str| need(record, Provider::Claude, version, binary, true);
        assert_eq!(claude(&good, "2.1", "this"), Need::Nothing);
        // A new AssCode build (once accepted, and then every tool was missing), a new CLI version, a first use.
        assert_eq!(claude(&good, "2.1", "new"), Need::Check);
        assert_eq!(claude(&good, "2.2", "this"), Need::Check);
        assert_eq!(claude(&Record::default(), "2.1", "this"), Need::Check);
        assert_eq!(need(&good, Provider::OpenAi, "1", "this", true), Need::Check, "only Claude was checked");
        assert_eq!(need(&good, Provider::Ollama, "", "this", true), Need::Nothing);
        assert_eq!(need(&good, Provider::Ollama, "", "new", true), Need::Check);
    }

    #[test]
    fn a_failed_check_refuses_with_the_reason_and_is_tried_again_later() {
        let mut bad = record();
        let cli = bad.clis.get_mut("claude").unwrap();
        cli.passed = false;
        cli.checks = vec![Case { name: "no built-in tool appeared".into(), passed: false, detail: "Bash".into() }];
        let Need::Refuse(reason) = need(&bad, Provider::Claude, "2.1", "this", true) else { panic!() };
        assert!(reason.contains("no built-in tool appeared (Bash)"), "{reason}");
        bad.clis.get_mut("claude").unwrap().time -= RETRY_SECS + 5;
        assert_eq!(need(&bad, Provider::Claude, "2.1", "this", true), Need::Check);
        // One tool off (web without network, say) does not stop the rest, and gets another chance a day later.
        let mut web = record();
        web.tools.insert("web_fetch".into(), ToolReport::default());
        assert_eq!(need(&web, Provider::Claude, "2.1", "this", true), Need::Nothing);
        web.time -= RETRY_TOOLS_SECS + 5;
        assert_eq!(need(&web, Provider::Claude, "2.1", "this", true), Need::Check);
    }
}
