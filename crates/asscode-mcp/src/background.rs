//! Background bash jobs: long commands (bakes, renders, builds) that outlive the tool server that started them. In a
//! chat every turn starts a new CLI, and with it a new tool server, so the job runs in its own detached process
//! (`asscode _bash-job DIR`, a new session) with everything it needs in `STORE/bash-jobs/<id>/`:
//!   spec.json   the command, time limit and the sandbox plan worked out when it was started (or, for a command on
//!               the owner's desktop, that it runs there and where it starts)
//!   runner.pid  the detached runner; for desktop jobs it owns the command's process group
//!   stop        a request to that runner to stop its desktop command
//!   log/output.log  everything the command prints, readable while it runs
//!   done.json   the exit status, written when the command ends
//!   applied.txt the copy-back report (empty collection marker for desktop jobs)
use crate::SandboxPlan;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// At most this many background jobs run at once.
pub const MAX_RUNNING: usize = 3;
/// And this many wait for a slot.
pub const MAX_QUEUED: usize = 12;
/// A background job's time limit: at most 6 hours in the sandbox.
pub const MAX_SECONDS: u64 = 6 * 3600;
/// On the owner's desktop a background job may run for a day (an eight-hour editor soak test fits).
pub const DESKTOP_MAX_SECONDS: u64 = asscode_sandbox::DESKTOP_MAX_SECONDS;

#[derive(Serialize, Deserialize)]
pub struct Spec {
    pub id: String,
    pub command: String,
    pub timeout_secs: u64,
    /// Unix seconds.
    pub started: u64,
    /// The sandbox it runs in. None for a command on the owner's desktop.
    #[serde(default)]
    pub plan: Option<SandboxPlan>,
    /// It runs on the owner's desktop, outside the sandbox (the owner had desktop commands switched on when it was
    /// started), beginning in `cwd`.
    #[serde(default)]
    pub desktop: bool,
    #[serde(default)]
    pub cwd: PathBuf,
}

impl Spec {
    /// The longest this kind of job may run.
    pub fn limit(&self) -> u64 {
        if self.desktop { DESKTOP_MAX_SECONDS } else { MAX_SECONDS }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Done {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    #[serde(default)]
    pub stopped: bool,
    /// The command could not run at all.
    #[serde(default)]
    pub error: String,
    /// What AssCode has to say about the run (a RAM sandbox's memory limit).
    #[serde(default)]
    pub note: String,
    pub ended: u64,
}

pub fn jobs_dir(store: &Path) -> PathBuf {
    store.join("bash-jobs")
}

pub fn new_id() -> String {
    format!("b{}", SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos()))
}

/// A job id as given by a model: `b` and digits only (it names a folder).
pub fn valid_id(id: &str) -> bool {
    id.len() <= 40 && id.starts_with('b') && id.len() > 1 && id[1..].bytes().all(|byte| byte.is_ascii_digit())
}

/// The runner's pid, if that process is still our runner for this job.
pub fn runner(dir: &Path) -> Option<i32> {
    let pid: i32 = fs::read_to_string(dir.join("runner.pid")).ok()?.trim().parse().ok()?;
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut args = cmdline.split(|byte| *byte == 0).skip(1);
    (args.next()? == b"_bash-job" && args.next()? == dir.as_os_str().as_encoded_bytes()).then_some(pid)
}

/// Jobs still running (by id).
pub fn running(store: &Path) -> Vec<String> {
    fs::read_dir(jobs_dir(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let dir = entry.path();
            !dir.join("done.json").exists() && !dir.join("queued").exists() && runner(&dir).is_some()
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Jobs waiting for a free slot, the one that asked first in front (ids are start times).
pub fn queued(store: &Path) -> Vec<String> {
    let mut waiting: Vec<String> = fs::read_dir(jobs_dir(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let dir = entry.path();
            dir.join("queued").exists() && !dir.join("done.json").exists() && runner(&dir).is_some()
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    waiting.sort_by(|a, b| (a.len(), a.as_str()).cmp(&(b.len(), b.as_str())));
    waiting
}

/// Start the detached runner for a job folder (its own session and process group; nothing tied to this process).
pub fn launch(dir: &Path) -> std::io::Result<()> {
    let exe = asscode_sandbox::spawn::this_program()?;
    let mut command = Command::new(exe);
    command.arg("_bash-job").arg(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = asscode_sandbox::spawn::spawn(&mut command)?;
    fs::write(dir.join("runner.pid"), child.id().to_string())?;
    // Reap short jobs while this server lives; init adopts a runner that outlives it.
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}

/// Stop a running job: the sandbox under the runner is ended (everything in it goes with it), the runner itself
/// stays to record how the job ended. For desktop jobs only the runner holding the child handle signals its group.
pub fn stop(dir: &Path, desktop: bool) -> bool {
    let Some(pid) = runner(dir) else { return false };
    if dir.join("done.json").exists() {
        return false;
    }
    if desktop || dir.join("queued").exists() {
        return fs::write(dir.join("stop"), []).is_ok();
    }
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    let mut stopped = false;
    for child in children.split_whitespace().filter_map(|child| child.parse::<i32>().ok()) {
        stopped |= unsafe { libc::kill(child, libc::SIGTERM) == 0 };
    }
    stopped
}

/// The end of a job's output (at most `limit` bytes, cut at a line start).
pub fn output_tail(dir: &Path, limit: usize) -> String {
    // An editor log can be gigabytes long. A status check needs only the last few KiB.
    let Ok(mut log) = fs::File::open(dir.join("log/output.log")) else { return String::new() };
    let Ok(meta) = log.metadata() else { return String::new() };
    let start = meta.len().saturating_sub(limit as u64);
    let mut bytes = Vec::new();
    if log.seek(SeekFrom::Start(start)).is_err() || log.take(limit as u64).read_to_end(&mut bytes).is_err() {
        return "[could not read the job log]".into();
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        let cut = text.find('\n').filter(|at| at + 1 < text.len()).map_or(0, |at| at + 1);
        format!("[... {} earlier bytes not shown]\n{}", start + cut as u64, &text[cut..])
    } else {
        text
    }
}

/// The runner (`asscode _bash-job DIR`): runs the job's command in its planned sandbox with the output going to the
/// log, then records how it ended. File changes stay in the job's overlay until a bash_job check applies them. A
/// command on the owner's desktop runs there instead: what it changes is changed at once, and nothing comes back.
pub fn run_job(dir: &Path) -> anyhow::Result<()> {
    let spec: Spec = serde_json::from_slice(&fs::read(dir.join("spec.json"))?)?;
    let limit = Duration::from_secs(spec.timeout_secs.clamp(1, spec.limit()));
    let mut stopped = false;
    // Started while every slot was busy: wait in line (first come, first served), then run as usual.
    if let Some(store) = dir.parent().and_then(Path::parent) {
        while dir.join("queued").exists() {
            if dir.join("stop").exists() {
                let ended = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
                let done = Done {
                    code: None,
                    signal: None,
                    timed_out: false,
                    stopped: true,
                    error: "stopped while it was waiting for a free slot; it never ran".into(),
                    note: String::new(),
                    ended,
                };
                asscode_store::storage::write_atomic(&dir.join("done.json"), &serde_json::to_vec(&done)?)?;
                return Ok(());
            }
            if running(store).len() < MAX_RUNNING && queued(store).first().is_some_and(|first| *first == spec.id) {
                fs::remove_file(dir.join("queued"))?;
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let authorized = |setting: fn(&asscode_store::settings::Settings) -> bool| {
        dir.parent().and_then(Path::parent).is_some_and(|store| {
            valid_id(&spec.id)
                && dir == jobs_dir(store).join(&spec.id)
                && setting(&asscode_store::settings::load(store))
        })
    };
    let outcome = match (&spec.plan, spec.desktop) {
        (None, true) => {
            let log = dir.join("log/output.log");
            let stop = dir.join("stop");
            if !authorized(|settings| settings.desktop) {
                Err(anyhow::anyhow!("desktop commands were not enabled at launch"))
            } else {
                asscode_sandbox::run_on_desktop_until(
                    &asscode_sandbox::Desktop { cwd: &spec.cwd, log: Some(&log) },
                    &spec.command,
                    limit,
                    || {
                        stopped = stop.exists();
                        stopped
                    },
                )
            }
        }
        (Some(plan), false) if plan.ram_scope == Some(asscode_sandbox::RamScope::Vm) && !authorized(|s| s.kvm) => {
            Err(anyhow::anyhow!("KVM was not enabled at launch"))
        }
        // The inner shell logs its command. Preserve errors from scope setup or bwrap before it starts, too.
        (Some(plan), false) => {
            plan.run(&format!("exec > /asscode-log/output.log 2>&1\n{}", spec.command), limit, Some(&dir.join("log")))
        }
        _ => Err(anyhow::anyhow!("job mode and sandbox plan disagree")),
    };
    let ended = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let done = match outcome {
        Ok(output) => Done {
            code: output.code,
            signal: output.signal,
            timed_out: output.timed_out,
            stopped,
            error: if !output.success() && spec.plan.is_some() { output.stderr } else { String::new() },
            note: output.note,
            ended,
        },
        Err(error) => Done {
            code: None,
            signal: None,
            timed_out: false,
            stopped,
            error: format!("{error:#}"),
            note: String::new(),
            ended,
        },
    };
    asscode_store::storage::write_atomic(&dir.join("done.json"), &serde_json::to_vec(&done)?)?;
    Ok(())
}
