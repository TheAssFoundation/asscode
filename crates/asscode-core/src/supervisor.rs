use crate::queue::{Claim, FixtureOutcome, Outcome, Queue, Step};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TICK: Duration = Duration::from_millis(100);
const TERM_GRACE: Duration = Duration::from_secs(20);
/// A model job's limit is time without any sign of work (its step's timeout); this ceiling ends even a busy one.
const JOB_CEILING: Duration = Duration::from_secs(6 * 3600);
/// How often a model job's activity is sampled.
const ACTIVITY_EVERY: Duration = Duration::from_secs(5);
const MAX_RESULT_BYTES: u64 = 1024 * 1024;

fn lock_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.join("supervisor.lock"))?)
}

pub fn online(path: &Path) -> Result<bool> {
    let file = match File::open(path.join("supervisor.lock")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Request a graceful shutdown without signaling a PID that might be stale.
pub fn request_stop(directory: &Path) -> Result<()> {
    asscode_store::storage::private_dir(directory, false)?;
    ensure!(online(directory)?, "the supervisor is not running");
    // A supervisor holds its lock a moment before it writes its generation; a stop asked in between (the owner's Stop
    // right after the app started, on a busy machine) waits for it instead of failing.
    let valid = |text: &str| {
        !text.is_empty() && text.len() <= 64 && text.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-')
    };
    let mut generation = String::new();
    for _ in 0..100 {
        generation = fs::read_to_string(directory.join("supervisor.lock"))?.trim().to_owned();
        if valid(&generation) || !online(directory)? {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    ensure!(online(directory)?, "the supervisor is not running");
    ensure!(valid(&generation), "the supervisor is still starting; try again");
    let request = directory.join(format!("stop-{generation}"));
    match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&request) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn serve(directory: &Path, slots: usize, fixtures: bool) -> Result<()> {
    ensure!((1..=16).contains(&slots), "worker slots must be between 1 and 16");
    asscode_store::storage::private_dir(directory, true)?;
    let directory = directory.canonicalize()?;
    let mut lock = lock_file(&directory)?;
    lock.try_lock().context("an AssCode supervisor already owns this store")?;
    let attempts = directory.join("attempts");
    asscode_store::storage::private_dir(&attempts, true)?;
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    // Ctrl+C is the owner's own stop, like the Stop button; SIGTERM is the session ending.
    let asked = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(libc::SIGINT, Arc::clone(&asked))?;
    let mut queue = Queue::open(&directory, true)?;
    let lost = queue.recover()?;
    if env::var_os("ASSCODE_NO_CONTINUE").is_none() {
        continue_cut_off(&mut queue, &directory, lost)?;
    }
    let generation = format!("{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos());
    lock.set_len(0)?;
    lock.write_all(generation.as_bytes())?;
    lock.sync_data()?;
    let stop_request = directory.join(format!("stop-{generation}"));
    let mut workers = Vec::<Worker>::new();

    loop {
        if stop_request.is_file() {
            stop.store(true, Ordering::Relaxed);
            asked.store(true, Ordering::Relaxed);
        }
        let stopping = stop.load(Ordering::Relaxed);
        let mut index = 0;
        while index < workers.len() {
            let worker = &mut workers[index];
            if let Some(outcome) = worker.poll(stopping, &queue)? {
                let artifact = if matches!(outcome, Outcome::Complete) {
                    worker.artifact.as_deref().and_then(Path::to_str)
                } else {
                    None
                };
                let mut stopped_because = None;
                if worker.budget.is_some()
                    && let Some(dir) = worker.artifact.as_deref().and_then(Path::parent)
                {
                    // A signal can stop a worker before it publishes the worktree for review.
                    if dir.join("isolation.json").is_file()
                        && !dir.join("branch.diff").exists()
                        && let Err(err) = crate::isolation::Review::seal(dir)
                    {
                        fs::write(
                            dir.join("branch-error.txt"),
                            format!("Worktree retained for manual recovery: {err:#}"),
                        )?;
                    }
                    let (status, default) = match outcome {
                        Outcome::Complete => ("done", "provider returned a structured result"),
                        Outcome::Blocked => ("blocked", "admission denied"),
                        Outcome::Idle => ("paused", "No activity detected. Resume retries this step."),
                        Outcome::TimedOut => ("failed", "worker exceeded timeout"),
                        Outcome::Stopped => ("blocked", "supervisor stopped or cancelled"),
                        Outcome::Failed => ("failed", "worker exited without valid success"),
                    };
                    let detail = if matches!(outcome, Outcome::Complete) {
                        fs::read(dir.join("contract.json"))
                            .ok()
                            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                            .and_then(|v| v["detail"].as_str().map(str::to_owned))
                    } else {
                        fs::read_to_string(dir.join("reason.txt")).ok()
                    }
                    .unwrap_or_else(|| default.into());
                    fs::write(
                        dir.join("exit.json"),
                        serde_json::to_vec(&serde_json::json!({"status":status,"detail":detail}))?,
                    )?;
                    stopped_because = stop_reason(&outcome, dir);
                }
                match outcome {
                    // Stopped by the session ending, not by the owner: the next supervisor continues it.
                    Outcome::Stopped if !asked.load(Ordering::Relaxed) => {
                        stopped_because = Some(crate::queue::SESSION_ENDED.to_owned());
                    }
                    // The step got through, so the next cut starts counting from one again.
                    Outcome::Complete => forget_continued(&directory, &worker.key)?,
                    _ => {}
                }
                queue.finish_with(&worker.key, outcome, artifact, stopped_because.as_deref())?;
                workers.swap_remove(index);
            } else {
                index += 1;
            }
        }
        if stopping {
            if workers.is_empty() {
                match fs::remove_file(&stop_request) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                return Ok(());
            }
        } else {
            while workers.len() < slots && !stop.load(Ordering::Relaxed) {
                let Some(claim) = queue.claim(fixtures)? else {
                    break;
                };
                if queue.cancel_requested(&claim.key)? {
                    queue.finish(&claim.key, Outcome::Stopped, None)?;
                    continue;
                }
                let key = claim.key.clone();
                match Worker::spawn(&attempts, claim) {
                    Ok(worker) => {
                        queue.started(&key, worker.child.id())?;
                        workers.push(worker);
                    }
                    Err(error) => {
                        eprintln!("{}", serde_json::json!({"task": key, "error": error.to_string()}));
                        queue.finish(&key, Outcome::Failed, None)?;
                    }
                }
            }
        }
        thread::sleep(TICK);
    }
}

/// How often in a row a cut-off step is put back in the queue without the owner; a finished step starts the count
/// again.
pub const MAX_CONTINUES: u32 = 3;
/// File in the store: task key -> automatic continuations since its last finished step. A file and not a column,
/// so an older AssCode can still open the queue after a rollback.
const CONTINUED: &str = "continued.json";

fn continued(directory: &Path) -> std::collections::BTreeMap<String, u32> {
    fs::read(directory.join(CONTINUED)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn save_continued(directory: &Path, counts: &std::collections::BTreeMap<String, u32>) -> Result<()> {
    let temporary = directory.join(format!("{CONTINUED}.new"));
    fs::write(&temporary, serde_json::to_vec(counts)?)?;
    Ok(fs::rename(temporary, directory.join(CONTINUED))?)
}

fn forget_continued(directory: &Path, key: &str) -> Result<()> {
    let mut counts = continued(directory);
    if counts.remove(key).is_some() {
        save_continued(directory, &counts)?;
    }
    Ok(())
}

/// Put the steps back in the queue that were cut off by the end of the session: those the lost supervisor was
/// running (`lost`) and those a supervisor stopped when the system told it to end. Steps the owner stopped stay
/// paused. After [`MAX_CONTINUES`] in a row without a finished step the task stays paused and says why.
fn continue_cut_off(queue: &mut Queue, directory: &Path, lost: Vec<String>) -> Result<()> {
    let mut keys = queue.paused_because(crate::queue::SESSION_ENDED)?;
    keys.extend(lost);
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        return Ok(());
    }
    let mut counts = continued(directory);
    for key in keys {
        let done = counts.get(&key).copied().unwrap_or(0);
        if done >= MAX_CONTINUES {
            counts.remove(&key);
            queue.explain_pause(
                &key,
                &format!(
                    "Cut off again. It was continued {MAX_CONTINUES} times in a row without finishing a step, so it \
                     waits for you: check what it left, then press Resume."
                ),
            )?;
            continue;
        }
        let reason = format!("Cut off when the session ended; continued by itself ({} of {MAX_CONTINUES})", done + 1);
        // A task that cannot be resumed (it had finished its last step) simply stays as it is.
        if queue.change(&key, "resume", &reason).is_ok() {
            counts.insert(key, done + 1);
        }
    }
    save_continued(directory, &counts)
}

struct Worker {
    key: String,
    child: Child,
    artifact: Option<PathBuf>,
    deadline: Instant,
    /// Model jobs: the step's timeout counts from the last sign of work, not from the start.
    activity: Option<Activity>,
    termination: Option<(Instant, Outcome)>,
    reaped: bool,
    budget: Option<(asscode_providers::Provider, Option<String>, Instant)>,
}

/// A model job's activity clock.
struct Activity {
    idle_limit: Duration,
    ceiling: Instant,
    last_seen: Instant,
    last_probe: Instant,
    sample: Sample,
    last_signal: &'static str,
}

/// What a job's processes and logs had done by one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sample {
    /// CPU time of every process in the worker's tree, in clock ticks.
    cpu_ticks: u64,
    /// Bytes read and written by those processes.
    io_bytes: u64,
    transcript: u64,
    tools: u64,
    progress: u64,
}

/// Between two samples ACTIVITY_EVERY apart: real work, or only the background noise an idle CLI makes (measured with
/// Claude's CLI waiting on a tool call: at most 8 ticks and about 1.2 KB per 5 s). Work is a growing transcript or tool
/// log, at least a tenth of a core, or at least 4 KiB of I/O (a model streaming its answer, a build).
fn signal(before: Sample, after: Sample) -> Option<&'static str> {
    let ticks_per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100).max(1);
    let cpu_floor = ticks_per_second * ACTIVITY_EVERY.as_secs() / 10;
    if after.tools > before.tools {
        Some("tool log update")
    } else if after.transcript > before.transcript {
        Some("model text")
    } else if after.progress > before.progress {
        Some("model stream progress")
    } else if after.cpu_ticks.saturating_sub(before.cpu_ticks) >= cpu_floor {
        Some("worker CPU activity")
    } else if after.io_bytes.saturating_sub(before.io_bytes) >= 4096 {
        Some("worker I/O")
    } else {
        None
    }
}

impl Activity {
    fn check(&mut self, now: Instant, probe: impl FnOnce() -> Sample) -> Option<(Outcome, String)> {
        if now >= self.ceiling {
            return Some((
                Outcome::TimedOut,
                format!("Stopped at the {} h ceiling for one job.", JOB_CEILING.as_secs() / 3600),
            ));
        }
        // Always check once at the deadline, even if the regular probe is a few milliseconds away.
        if now.duration_since(self.last_probe) >= ACTIVITY_EVERY
            || now.duration_since(self.last_seen) >= self.idle_limit
        {
            let sample = probe();
            if let Some(source) = signal(self.sample, sample) {
                self.last_signal = source;
                self.last_seen = now;
            }
            self.sample = sample;
            self.last_probe = now;
        }
        let idle = now.duration_since(self.last_seen);
        if idle < self.idle_limit {
            return None;
        }
        let seconds = idle.as_secs();
        let duration = if seconds >= 60 { format!("{} min", seconds / 60) } else { format!("{seconds} s") };
        Some((
            Outcome::Idle,
            format!(
                "Paused after {duration} without detected activity. Last signal was {}. Check prior changes before pressing Resume, which retries this step.",
                self.last_signal
            ),
        ))
    }
}

/// What the job has done so far: CPU time and bytes read or written by every process in the worker's tree (the model
/// CLI receiving a long answer, a build in bash, the tool server), plus the size of its live transcript and tool log.
fn activity_sample(root: u32, dir: Option<&Path>) -> Sample {
    let mut parents: Vec<(u32, u32)> = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
            let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
            let Some(after) = stat.rfind(')').map(|at| &stat[at + 2..]) else { continue };
            if let Some(ppid) = after.split_whitespace().nth(1).and_then(|value| value.parse().ok()) {
                parents.push((pid, ppid));
            }
        }
    }
    let mut tree = vec![root];
    let mut index = 0;
    while index < tree.len() {
        let parent = tree[index];
        tree.extend(parents.iter().filter(|(_, ppid)| *ppid == parent).map(|(pid, _)| *pid));
        index += 1;
    }
    let mut sample = Sample::default();
    for pid in tree {
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(after) = stat.rfind(')').map(|at| &stat[at + 2..])
        {
            // Fields 14 and 15 (utime, stime) are the 12th and 13th after the command name.
            let fields: Vec<&str> = after.split_whitespace().collect();
            for index in [11, 12] {
                sample.cpu_ticks += fields.get(index).and_then(|value| value.parse::<u64>().ok()).unwrap_or(0);
            }
        }
        if let Ok(io) = fs::read_to_string(format!("/proc/{pid}/io")) {
            for line in io.lines().filter(|line| line.starts_with("rchar:") || line.starts_with("wchar:")) {
                sample.io_bytes += line[6..].trim().parse::<u64>().unwrap_or(0);
            }
        }
    }
    if let Some(dir) = dir {
        for base in [dir.to_path_buf(), dir.join("review")] {
            let size = |name: &str| fs::metadata(base.join(name)).map(|meta| meta.len()).unwrap_or(0);
            sample.transcript += size("stream.txt");
            sample.tools += size("tools.jsonl");
            sample.progress += size("model.progress");
        }
    }
    sample
}

impl Worker {
    fn spawn(attempts: &Path, claim: Claim) -> Result<Self> {
        let mut artifact = None;
        let timeout;
        let mut command;
        match claim.step.clone() {
            Step::Fixture { millis, outcome } => {
                command = Command::new(asscode_sandbox::spawn::this_program()?);
                command.args([
                    "_fixture",
                    &millis.to_string(),
                    match outcome {
                        FixtureOutcome::Pass => "0",
                        FixtureOutcome::Fail => "4",
                        FixtureOutcome::Busy => "3",
                    },
                ]);
                timeout = Duration::from_millis(millis) + Duration::from_secs(5);
            }
            Step::Intern { model, category, prompt, schema, input, timeout_secs } => {
                let home = PathBuf::from(env::var_os("HOME").context("HOME is required for the shared intern guard")?);
                ensure!(home.is_absolute(), "HOME must be absolute");
                let attempt = attempts.join(claim.attempt.to_string());
                fs::create_dir(&attempt).context("cannot create unique worker attempt directory")?;
                let output = attempt.join("result.json");
                let prompt = if claim.feedback.is_empty() {
                    prompt
                } else {
                    let revised = attempt.join("prompt.txt");
                    let text = format!(
                        "{}\n\nOwner revision requests (oldest first):\n{}",
                        fs::read_to_string(prompt)?,
                        claim.feedback.join("\n")
                    );
                    write_new(&revised, text.as_bytes())?;
                    revised
                };
                command = Command::new(home.join(".config/agent-rules/bin/intern"));
                command
                    .env_clear()
                    .env("HOME", &home)
                    .args(["run", "--model"])
                    .arg(&model)
                    .args(["--category"])
                    .arg(&category)
                    .args(["--agent", "asscode", "--wait", "0", "--prompt-file"])
                    .arg(prompt)
                    .arg("--schema")
                    .arg(schema)
                    .arg("--out")
                    .arg(&output);
                if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR") {
                    command.env("XDG_RUNTIME_DIR", runtime);
                }
                if let Some(input) = input {
                    command.arg("--input").arg(input);
                }
                artifact = Some(output);
                timeout = Duration::from_secs(timeout_secs);
            }
            Step::Provider { timeout_secs, .. } => {
                let attempt = attempts.join(claim.attempt.to_string());
                fs::create_dir(&attempt).context("cannot create unique worker attempt directory")?;
                write_new(&attempt.join("task"), claim.key.as_bytes())?;
                write_new(&attempt.join("step"), claim.step_index.to_string().as_bytes())?;
                if !claim.feedback.is_empty() {
                    write_new(&attempt.join("feedback.txt"), claim.feedback.join("\n").as_bytes())?;
                }
                command = Command::new(asscode_sandbox::spawn::this_program()?);
                command.arg("_provider").arg(&attempt).arg(serde_json::to_string(&claim.step)?);
                artifact = Some(attempt.join("result.json"));
                timeout = Duration::from_secs(timeout_secs);
            }
        }
        command
            .env("PATH", "/usr/bin:/bin")
            .current_dir(attempts)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // pre_exec runs in the forked child. Only async-signal-safe operations here.
        // Parent ID must match both before and after installing the death signal.
        let parent = std::process::id();
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() as u32 != parent {
                    libc::_exit(125);
                }
                Ok(())
            });
        }
        let child = asscode_sandbox::spawn::spawn(&mut command)
            .with_context(|| format!("could not start worker for step {}", claim.step_index))?;
        Ok(Self {
            key: claim.key,
            child,
            artifact,
            deadline: Instant::now() + timeout,
            activity: matches!(claim.step, Step::Provider { .. }).then(|| Activity {
                idle_limit: timeout,
                ceiling: Instant::now() + JOB_CEILING.max(timeout),
                last_seen: Instant::now(),
                last_probe: Instant::now(),
                sample: Sample::default(),
                last_signal: "worker start",
            }),
            termination: None,
            reaped: false,
            budget: match claim.step {
                Step::Provider { provider, model, .. } => Some((provider, model, Instant::now())),
                _ => None,
            },
        })
    }

    fn poll(&mut self, stopping: bool, queue: &Queue) -> Result<Option<Outcome>> {
        if let Some(status) = self.child.try_wait()? {
            self.reaped = true;
            let outcome = match self.termination.take() {
                Some((_, outcome)) => outcome,
                None => self.check_result(status),
            };
            return Ok(Some(outcome));
        }
        if let Some((sent_at, _)) = self.termination {
            if sent_at.elapsed() >= TERM_GRACE {
                self.child.kill()?;
            }
            return Ok(None);
        }
        let mut exhausted = false;
        if let Some((provider, model, last)) = &mut self.budget
            && last.elapsed() >= Duration::from_secs(3)
            && let Some(dir) = self.artifact.as_deref().and_then(Path::parent)
        {
            *last = Instant::now();
            let result = if let Ok(id) = fs::read_to_string(dir.join("reviewing")) {
                asscode_providers::Provider::parse(&id).and_then(|p| crate::job::usage(&dir.join("review"), p, None))
            } else {
                crate::job::usage(dir, *provider, model.as_deref())
            };
            if let Err(e) = result {
                exhausted = true;
                fs::write(
                    dir.join("reason.txt"),
                    format!("Usage guard stopped job: {}", e.to_string().replace("; nothing was sent", "")),
                )?;
            }
        }
        let reason = if exhausted {
            Some(Outcome::Blocked)
        } else if stopping || queue.cancel_requested(&self.key)? {
            Some(Outcome::Stopped)
        } else if let Some(activity) = &mut self.activity {
            let dir = self.artifact.as_deref().and_then(Path::parent);
            activity.check(Instant::now(), || activity_sample(self.child.id(), dir)).map(|(outcome, why)| {
                if let Some(dir) = dir {
                    let _ = fs::write(dir.join("reason.txt"), why);
                }
                outcome
            })
        } else if Instant::now() >= self.deadline {
            Some(Outcome::TimedOut)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.terminate()?;
            self.termination = Some((Instant::now(), reason));
        }
        Ok(None)
    }

    fn terminate(&mut self) -> io::Result<()> {
        // `Child` still owns an unreaped PID. A terminated child remains a zombie
        // until we reap it, so its PID cannot be reassigned between check and signal.
        let pid = self.child.id() as libc::pid_t;
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ESRCH) => Ok(()),
            _ => Err(error),
        }
    }

    fn check_result(&self, status: ExitStatus) -> Outcome {
        match status.code() {
            Some(0) if self.artifact.as_ref().is_none_or(|path| valid_result(path)) => Outcome::Complete,
            Some(3) => Outcome::Blocked,
            _ => Outcome::Failed,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let _ = self.terminate();
        let start = Instant::now();
        while start.elapsed() < TERM_GRACE {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(TICK);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// Entry point of a provider worker process: `<exe> _provider ATTEMPT_DIR STEP_JSON`. Exit 0 with
/// `result.json` written, 3 when blocked (admission refused, provider unusable; reason in `reason.txt`),
/// 4 when the call failed (reason in `reason.txt`).
pub fn provider_worker(attempt: &Path, step: &str) -> i32 {
    let outcome = (|| -> std::result::Result<(), asscode_providers::Stop> {
        let step: Step = serde_json::from_str(step)?;
        let Step::Provider { provider, model, prompt, policy, repository, reviewer, .. } = step else {
            return Err(asscode_providers::Stop::Failed(anyhow::anyhow!("not a provider step")));
        };
        let mut text = String::new();
        File::open(&prompt)?.take(256 * 1024).read_to_string(&mut text)?;
        // The store is the attempt's grandparent (STORE/attempts/N), never something the model chose.
        let store = attempt.parent().and_then(Path::parent).map(Path::to_path_buf);
        let tools = match (policy, store) {
            (Some(policy), Some(store)) => Some(asscode_providers::ToolAccess { policy, store }),
            _ => None,
        };
        let job = asscode_providers::Job { provider, model, prompt: text, tools };
        crate::job::execute(job, attempt, repository.as_deref(), reviewer)
    })();
    let (code, reason) = match outcome {
        Ok(()) => return 0,
        Err(asscode_providers::Stop::Blocked(reason)) => (3, reason),
        Err(asscode_providers::Stop::Failed(error)) => (4, format!("{error:#}")),
    };
    let _ = write_new(&attempt.join("reason.txt"), reason.as_bytes());
    code
}

/// The queue's reason for a provider step that ended without success: the worker's own account (`reason.txt`), saying
/// when the model reported the blocker or failure itself and when only the advisory review was stopped. `None` (no
/// account, or success) keeps the queue's own wording.
fn stop_reason(outcome: &Outcome, dir: &Path) -> Option<String> {
    if matches!(outcome, Outcome::Complete) {
        return None;
    }
    let reason = fs::read_to_string(dir.join("reason.txt")).ok()?;
    let reason = reason.trim();
    if reason.is_empty() {
        return None;
    }
    // job::execute writes contract.json from the model's final answer before it acts on that answer.
    let answered = fs::read(dir.join("contract.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|contract| contract["status"].as_str().map(str::to_owned));
    Some(match (outcome, answered.as_deref()) {
        (Outcome::Blocked, Some("blocked")) => format!("the model reported it is blocked: {reason}"),
        (Outcome::Failed, Some("failed")) => format!("the model reported it failed: {reason}"),
        (Outcome::Blocked, Some("done")) => format!("the work finished, but its advisory review was stopped: {reason}"),
        _ => reason.to_owned(),
    })
}

fn valid_result(path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) else {
        return false;
    };
    if !file.metadata().is_ok_and(|data| data.is_file() && data.len() <= MAX_RESULT_BYTES) {
        return false;
    }
    let mut bytes = Vec::new();
    file.take(MAX_RESULT_BYTES + 1).read_to_end(&mut bytes).is_ok()
        && bytes.len() as u64 <= MAX_RESULT_BYTES
        && serde_json::from_slice::<serde_json::Value>(&bytes).is_ok()
}

#[cfg(test)]
mod stop_tests {
    use super::*;

    /// The lock is held before the generation is written: a stop asked in that gap waits for it.
    #[test]
    fn a_stop_right_after_start_waits_for_the_generation() {
        let sandbox = tempfile::tempdir().unwrap();
        let store = sandbox.path().join("store");
        asscode_store::storage::private_dir(&store, true).unwrap();
        let lock =
            OpenOptions::new().create(true).truncate(true).write(true).open(store.join("supervisor.lock")).unwrap();
        lock.lock().unwrap();
        assert!(online(&store).unwrap());
        let writer = {
            let path = store.join("supervisor.lock");
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                fs::write(path, "1234-5").unwrap();
            })
        };
        request_stop(&store).unwrap();
        writer.join().unwrap();
        assert!(store.join("stop-1234-5").is_file());
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// Run `script` in its own process group; the guard kills exactly that group.
    struct Group(Child);
    impl Drop for Group {
        fn drop(&mut self) {
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }
    fn group(script: &str) -> Group {
        Group(Command::new("/bin/sh").arg("-c").arg(script).process_group(0).spawn().unwrap())
    }
    /// Two samples ACTIVITY_EVERY apart, as the supervisor takes them.
    fn works(root: u32) -> bool {
        let first = activity_sample(root, None);
        std::thread::sleep(ACTIVITY_EVERY);
        signal(first, activity_sample(root, None)).is_some()
    }

    #[test]
    fn silent_worker_is_reaped_before_pause() {
        use crate::queue::{Priority, TaskKind, TaskSpec};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut queue = Queue::open(&dir.join("store"), true).unwrap();
        queue
            .add(TaskSpec {
                key: "quiet".into(),
                title: "Quiet worker".into(),
                priority: Priority::Normal,
                handoff_key: None,
                resources: vec![],
                after: vec![],
                steps: vec![Step::Fixture { millis: 1, outcome: FixtureOutcome::Busy }],
                kind: TaskKind::General,
                gameplay: None,
            })
            .unwrap();
        let claim = queue.claim(true).unwrap().unwrap();
        let child = Command::new("/usr/bin/sleep").arg("30").spawn().unwrap();
        queue.started(&claim.key, child.id()).unwrap();
        let now = Instant::now();
        let mut worker = Worker {
            key: claim.key,
            child,
            artifact: Some(dir.join("result.json")),
            deadline: now,
            activity: Some(Activity {
                idle_limit: Duration::from_secs(1),
                ceiling: now + JOB_CEILING,
                last_seen: now,
                last_probe: now,
                sample: Sample::default(),
                last_signal: "worker start",
            }),
            termination: None,
            reaped: false,
            budget: None,
        };
        let outcome = loop {
            if let Some(outcome) = worker.poll(false, &queue).unwrap() {
                break outcome;
            }
            assert!(now.elapsed() < Duration::from_secs(6));
            thread::sleep(TICK);
        };
        assert!(worker.reaped && matches!(outcome, Outcome::Idle));
        let detail = stop_reason(&outcome, dir).unwrap();
        assert!(detail.contains("Resume"));
        queue.finish_with(&worker.key, outcome, None, Some(&detail)).unwrap();
        assert_eq!(queue.list(true).unwrap()[0].state, "paused");
    }

    #[test]
    fn idle_boundary_resamples_and_hard_ceiling_wins() {
        let start = Instant::now();
        let limit = Duration::from_secs(900);
        let mut clock = Activity {
            idle_limit: limit,
            ceiling: start + JOB_CEILING,
            last_seen: start,
            last_probe: start + limit - Duration::from_millis(50),
            sample: Sample::default(),
            last_signal: "worker start",
        };
        let small = Sample { progress: 1, ..Sample::default() };
        assert!(clock.check(start + limit, || small).is_none());
        assert!(clock.check(start + limit * 2 - Duration::from_millis(1), || small).is_none());
        let (outcome, reason) = clock.check(start + limit * 2, || small).unwrap();
        assert!(matches!(outcome, Outcome::Idle));
        assert!(reason.contains("15 min") && reason.contains("model stream progress"));
        assert!(matches!(clock.check(start + JOB_CEILING, || panic!()), Some((Outcome::TimedOut, _))));
    }

    #[test]
    fn review_and_small_progress_are_observed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("review")).unwrap();
        let job = group("sleep 30 & wait");
        let sample = || activity_sample(job.0.id(), Some(dir));
        for (name, source) in [
            ("model.progress", "model stream progress"),
            ("review/stream.txt", "model text"),
            ("review/model.progress", "model stream progress"),
            ("tools.jsonl", "tool log update"),
        ] {
            let before = sample();
            fs::write(dir.join(name), ".").unwrap();
            assert_eq!(signal(before, sample()), Some(source));
        }
    }

    #[test]
    fn a_waiting_job_reads_as_idle() {
        let job = group("sleep 30 & wait");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!works(job.0.id()), "sleeping processes do no work");
    }

    /// An idle model CLI is never perfectly still (timers, small log writes): that noise is not work.
    #[test]
    fn background_noise_is_not_work() {
        // One long-lived process, like the CLI (a new process per read would count its own start-up).
        let job = group(
            r#"exec python3 -c 'import time
f = open("/dev/zero", "rb")
while True:
    f.read(300); time.sleep(1)'"#,
        );
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!works(job.0.id()), "a few hundred bytes a second is noise");
    }

    /// A build deep in the tree (model CLI > tool server > bash > compiler) keeps the job alive.
    #[test]
    fn work_in_a_grandchild_counts() {
        let job = group("sh -c 'while :; do :; done' & wait");
        std::thread::sleep(Duration::from_millis(300));
        assert!(works(job.0.id()), "a busy grandchild is activity");
    }

    /// A model streaming its answer (many KB) counts.
    #[test]
    fn streaming_data_counts() {
        let job = group(
            r#"exec python3 -c 'import time
f = open("/dev/zero", "rb")
while True:
    f.read(65536); time.sleep(0.5)'"#,
        );
        std::thread::sleep(Duration::from_millis(1500));
        assert!(works(job.0.id()), "tens of KB per second is work");
    }

    #[test]
    fn a_growing_transcript_counts() {
        let dir = tempfile::tempdir().unwrap();
        let job = group("sleep 30 & wait");
        let before = activity_sample(job.0.id(), Some(dir.path()));
        fs::write(dir.path().join("stream.txt"), "the model said something").unwrap();
        assert!(signal(before, activity_sample(job.0.id(), Some(dir.path()))).is_some());
    }
}

#[cfg(test)]
mod stop_reason_tests {
    use super::*;

    fn attempt(reason: Option<&str>, contract: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        if let Some(reason) = reason {
            fs::write(dir.path().join("reason.txt"), reason).unwrap();
        }
        if let Some(status) = contract {
            let contract = serde_json::json!({"status": status, "detail": "x", "passing_check": false});
            fs::write(dir.path().join("contract.json"), contract.to_string()).unwrap();
        }
        dir
    }

    /// The EngineWire handoff: the model did the work, then answered "blocked" (owner-only checks). The usage guard
    /// had admitted it; the queue must say the model reported the blocker.
    #[test]
    fn a_blocker_the_model_reported_is_named_as_such() {
        let dir = attempt(Some("0/10 live checks verified. Owner-only Unreal startup.\n"), Some("blocked"));
        assert_eq!(
            stop_reason(&Outcome::Blocked, dir.path()).as_deref(),
            Some("the model reported it is blocked: 0/10 live checks verified. Owner-only Unreal startup.")
        );
        let dir = attempt(Some("tests fail"), Some("failed"));
        assert_eq!(
            stop_reason(&Outcome::Failed, dir.path()).as_deref(),
            Some("the model reported it failed: tests fail")
        );
    }

    /// A guard or admission stop keeps the guard's own words.
    #[test]
    fn a_guard_stop_keeps_its_own_words() {
        let words = "Usage guard stopped job: the Claude plan-limit reading is older than 15 minutes";
        let dir = attempt(Some(words), None);
        assert_eq!(stop_reason(&Outcome::Blocked, dir.path()).as_deref(), Some(words));
    }

    /// The main answer was "done", so only the advisory review can have been refused.
    #[test]
    fn a_refused_review_says_the_work_finished() {
        let dir = attempt(Some("the Usage Meter has no ChatGPT plan-limit reading; nothing was sent."), Some("done"));
        assert_eq!(
            stop_reason(&Outcome::Blocked, dir.path()).as_deref(),
            Some(
                "the work finished, but its advisory review was stopped: the Usage Meter has no ChatGPT plan-limit \
                 reading; nothing was sent."
            )
        );
    }

    #[test]
    fn success_or_no_reason_leaves_the_queue_wording() {
        let dir = attempt(Some("anything"), Some("done"));
        assert_eq!(stop_reason(&Outcome::Complete, dir.path()), None);
        let dir = attempt(None, Some("blocked"));
        assert_eq!(stop_reason(&Outcome::Blocked, dir.path()), None);
        let dir = attempt(Some("  \n"), None);
        assert_eq!(stop_reason(&Outcome::Blocked, dir.path()), None);
    }
}

#[cfg(test)]
mod continue_tests {
    use super::*;
    use crate::queue::{Priority, SESSION_ENDED, TaskKind, TaskSpec};

    fn claimed(queue: &mut Queue, key: &str) {
        queue
            .add(TaskSpec {
                key: key.into(),
                title: "Brief".into(),
                priority: Priority::Normal,
                handoff_key: None,
                resources: vec![],
                after: vec![],
                steps: vec![Step::Fixture { millis: 1, outcome: FixtureOutcome::Busy }],
                kind: TaskKind::General,
                gameplay: None,
            })
            .unwrap();
        assert_eq!(queue.claim(true).unwrap().unwrap().key, key);
    }

    fn task(queue: &Queue, key: &str) -> (String, String) {
        let task = queue.list(true).unwrap().into_iter().find(|task| task.key == key).unwrap();
        (task.state, task.reason)
    }

    /// What a new supervisor does with the steps the last one left: lost and session-ended ones go back in the
    /// queue, the owner's stop stays paused, and after three continuations in a row the task waits for the owner.
    #[test]
    fn cut_off_steps_continue_and_owner_stops_do_not() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = dir.path().join("store");
        let mut queue = Queue::open(&store, true)?;
        for key in ["lost", "ended", "owner"] {
            claimed(&mut queue, key);
        }
        queue.finish_with("ended", Outcome::Stopped, None, Some(SESSION_ENDED))?;
        queue.finish("owner", Outcome::Stopped, None)?;
        // "lost" is still marked running: its supervisor was killed.
        let lost = queue.recover()?;
        assert_eq!(lost, ["lost"]);
        assert_eq!(task(&queue, "lost").0, "paused");
        continue_cut_off(&mut queue, &store, lost)?;
        assert_eq!(
            task(&queue, "lost"),
            ("queued".into(), "Cut off when the session ended; continued by itself (1 of 3)".into())
        );
        assert_eq!(task(&queue, "ended").0, "queued");
        assert_eq!(task(&queue, "owner"), ("paused".into(), crate::queue::OWNER_STOPPED.into()));

        // Cut off three more times without a finished step: the fourth time it waits.
        for round in 2..=4 {
            while queue.claim(true)?.is_some() {}
            let mut lost = queue.recover()?;
            lost.sort();
            assert_eq!(lost, ["ended", "lost"]);
            continue_cut_off(&mut queue, &store, lost)?;
            let (state, reason) = task(&queue, "lost");
            if round <= 3 {
                assert_eq!((state.as_str(), reason.contains(&format!("({round} of 3)"))), ("queued", true), "{reason}");
            } else {
                assert_eq!((state.as_str(), reason.starts_with("Cut off again.")), ("paused", true), "{reason}");
            }
        }
        // Nothing new was lost: a second supervisor start leaves the waiting tasks alone.
        continue_cut_off(&mut queue, &store, Vec::new())?;
        assert_eq!(task(&queue, "lost").0, "paused");

        // Waiting for the owner, the count is forgotten: their Resume gets three continuations again.
        assert!(continued(&store).is_empty());
        // A finished step forgets it too.
        claimed(&mut queue, "fresh");
        let lost = queue.recover()?;
        continue_cut_off(&mut queue, &store, lost)?;
        assert_eq!(continued(&store).get("fresh"), Some(&1));
        forget_continued(&store, "fresh")?;
        assert_eq!(continued(&store).get("fresh"), None);
        Ok(())
    }
}
