//! What a RAM sandbox's memory limit did to a command: watched from outside while it runs, said in plain words after.
//!
//! A command that needs more than its scope has does not fail at once. The kernel makes it wait for memory, for as
//! long as its time limit lasts, and that waiting also shows in the machine-wide figure other programs read
//! (/proc/pressure/memory). 28 Dec 2026: a render in the 1 GiB scope waited 59 % of the time for 15 minutes, its
//! result said only "timed out", and another project's guard slowed to one worker because of it.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::RamScope;

/// How far back the watch looks when it decides that a command is stuck at its limit.
const WINDOW: Duration = Duration::from_secs(30);
/// Stuck: at least this share of the window was spent waiting for memory by every process of the scope.
const STUCK_PERCENT: u64 = 50;
/// Waiting worth a line in the result, in seconds.
const WORTH_SAYING: u64 = 5;
const EVERY: Duration = Duration::from_millis(500);

pub(crate) struct Watch {
    scope: RamScope,
    pid: u32,
    dir: Option<PathBuf>,
    next: Instant,
    /// (when, microseconds every process of the scope had waited for memory by then)
    waited: VecDeque<(Instant, u64)>,
    first: Option<u64>,
    last: u64,
    peak: u64,
    killed: u64,
    stopped: bool,
}

impl Watch {
    pub(crate) fn new(scope: RamScope, pid: u32) -> Self {
        Self {
            scope,
            pid,
            dir: None,
            next: Instant::now(),
            waited: VecDeque::new(),
            first: None,
            last: 0,
            peak: 0,
            killed: 0,
            stopped: false,
        }
    }

    /// Look at the scope now and then. True when the command should be stopped: a `small` scope that has done
    /// little but wait for memory for the whole window will not get anywhere, and holds the machine up meanwhile.
    pub(crate) fn stuck(&mut self) -> bool {
        // Every call (the caller looks every few milliseconds): how far it got and whether the kernel ended
        // something. The scope is gone the moment its last process ends, so this cannot wait for the end.
        self.look();
        let now = Instant::now();
        if now < self.next {
            return false;
        }
        self.next = now + EVERY;
        if self.dir.is_none() {
            self.dir = scope_dir(self.pid, self.scope.memory_mib().1 << 20);
            self.next = now + if self.dir.is_some() { EVERY } else { Duration::from_millis(20) };
        }
        let Some(dir) = &self.dir else { return false };
        let Some(total) = fs::read_to_string(dir.join("memory.pressure")).ok().and_then(|text| waited_micros(&text))
        else {
            return false;
        };
        self.first.get_or_insert(total);
        self.last = total;
        self.waited.push_back((now, total));
        while self.waited.front().is_some_and(|(at, _)| now.duration_since(*at) > WINDOW + EVERY) {
            self.waited.pop_front();
        }
        let (oldest, before) = self.waited[0];
        self.stopped = self.scope == RamScope::Small && stuck(now.duration_since(oldest), total - before.min(total));
        self.stopped
    }

    /// How far it got and whether the kernel ended something. Also called once more when the command has ended:
    /// systemd takes a moment to remove the emptied scope.
    pub(crate) fn look(&mut self) {
        let Some(dir) = &self.dir else { return };
        if let Ok(text) = fs::read_to_string(dir.join("memory.events")) {
            self.killed = self.killed.max(event(&text, "oom_kill"));
        }
        if let Ok(text) = fs::read_to_string(dir.join("memory.peak")) {
            self.peak = self.peak.max(text.trim().parse().unwrap_or(0));
        }
    }

    /// One paragraph for the model, or nothing when the limit played no part.
    pub(crate) fn note(&self) -> String {
        let waited = Duration::from_micros(self.last.saturating_sub(self.first.unwrap_or(self.last)));
        note(self.scope, self.stopped, waited, self.killed, self.peak)
    }
}

fn stuck(window: Duration, waited_micros: u64) -> bool {
    window >= WINDOW && u128::from(waited_micros) * 100 >= window.as_micros() * u128::from(STUCK_PERCENT)
}

fn note(scope: RamScope, stopped: bool, waited: Duration, killed: u64, peak: u64) -> String {
    if !stopped && killed == 0 && waited.as_secs() < WORTH_SAYING {
        return String::new();
    }
    let limit = scope.memory_mib().1;
    let mut text =
        format!("[AssCode] This command ran into the memory limit of ram_scope \"{}\" ({limit} MiB", scope.name());
    if peak > 0 {
        text.push_str(&format!(", it reached {} MiB", peak >> 20));
    }
    text.push_str("; files in /tmp count as memory).");
    if stopped {
        text.push_str(&format!(
            " AssCode stopped it: for {} s it did little but wait for memory, which also slows other work on this \
             computer.",
            WINDOW.as_secs()
        ));
    } else {
        if killed > 0 {
            text.push_str(&format!(" The kernel ended {killed} of its processes for it."));
        }
        if waited.as_secs() >= WORTH_SAYING {
            text.push_str(&format!(" It spent {} s waiting for memory.", waited.as_secs()));
        }
    }
    text.push_str(match scope {
        RamScope::Small => " Do not repeat it as it is: run it with ram_scope: \"build\", or make it need less.",
        _ => " Do not repeat it as it is: fewer jobs at once (-j), or less kept in /tmp and /ram.",
    });
    text
}

/// The cgroup folder of the scope the sandbox runs in: the one `pid` is in, once systemd has moved it there. Only a
/// folder that carries exactly this scope's limit is taken, so the caller's own cgroup is never mistaken for it.
fn scope_dir(pid: u32, limit: u64) -> Option<PathBuf> {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = text.lines().find_map(|line| line.strip_prefix("0::"))?;
    let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    let max = fs::read_to_string(dir.join("memory.max")).ok()?;
    (path.ends_with(".scope") && max.trim().parse() == Ok(limit)).then_some(dir)
}

/// The "full" line of memory.pressure: microseconds in which nothing in the group could run for want of memory.
fn waited_micros(pressure: &str) -> Option<u64> {
    pressure
        .lines()
        .find(|line| line.starts_with("full "))?
        .split(' ')
        .find_map(|part| part.strip_prefix("total="))?
        .parse()
        .ok()
}

fn event(events: &str, name: &str) -> u64 {
    events
        .lines()
        .find_map(|line| line.strip_prefix(name).and_then(|rest| rest.strip_prefix(' ')))
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or(0)
}

#[test]
fn a_command_stuck_at_its_memory_limit_is_named_and_a_quiet_one_is_not() {
    let pressure = "some avg10=59.54 avg60=54.55 avg300=28.26 total=116702755\n\
                    full avg10=59.47 avg60=54.52 avg300=28.26 total=116670138\n";
    assert_eq!(waited_micros(pressure), Some(116_670_138));
    assert_eq!(waited_micros("some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"), None);
    let events = "low 0\nhigh 27664\nmax 12\noom 3\noom_kill 2\noom_group_kill 0\n";
    assert_eq!((event(events, "oom_kill"), event(events, "oom"), event(events, "nothing")), (2, 3, 0));

    // What was measured on 28 Dec (59 % of the time waiting) is stuck; a short wait or a short look is not.
    let secs = Duration::from_secs;
    assert!(stuck(secs(30), 17_700_000));
    assert!(!stuck(secs(30), 14_000_000));
    assert!(!stuck(secs(10), 9_000_000));

    assert_eq!(note(RamScope::Small, false, secs(4), 0, 500 << 20), "");
    let stopped = note(RamScope::Small, true, secs(18), 0, 4000 << 20);
    assert!(
        stopped.contains("AssCode stopped it")
            && stopped.contains("ram_scope: \"build\"")
            && stopped.contains("4000 MiB")
    );
    let killed = note(RamScope::Small, false, secs(1), 2, 0);
    assert!(killed.contains("ended 2 of its processes") && !killed.contains("waiting for memory"));
    let slow = note(RamScope::Build, false, secs(90), 0, 0);
    assert!(slow.contains("90 s waiting for memory") && slow.contains("fewer jobs") && !slow.contains("stopped"));
}

/// The real thing, on scopes of its own (no RAM job slot needed): a command that takes more than the limit is ended by
/// the kernel and named; one that only waits for memory is stopped after the window and named; a modest one is not.
#[test]
#[ignore = "requires a systemd user manager with cgroup v2; takes about 40 s"]
fn live_a_scope_at_its_limit_is_seen_from_outside() {
    use std::process::{Command, Stdio};
    let max = RamScope::Small.memory_mib().1;
    let run = |high: u64, python: &str| {
        let mut child = Command::new("/usr/bin/systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect", "-p", "MemorySwapMax=0"])
            .args(["-p", &format!("MemoryHigh={high}M"), "-p", &format!("MemoryMax={max}M")])
            .args(["/usr/bin/bash", "-c", &format!("/usr/bin/python3 -c '{python}'; echo ended $?")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut watch = Watch::new(RamScope::Small, child.id());
        let started = Instant::now();
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if watch.stuck() {
                child.kill().unwrap();
                child.wait().unwrap();
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(120), "neither ended nor stopped");
            std::thread::sleep(Duration::from_millis(5));
        }
        watch.look();
        (watch.note(), started.elapsed())
    };
    let (note, _) = run(max, "x = bytes(64 << 20)");
    assert_eq!(note, "");
    let (note, took) = run(max, &format!("x = b\"x\" * ({} << 20)", max + 1024));
    println!("over the limit, after {took:?}: {note}");
    assert!(note.contains("The kernel ended 1 of its processes") && took < Duration::from_secs(30), "{note}");
    // A slowing-down zone as the small scope had until 1.0.42: 600 MiB wanted, 200 allowed before waiting begins.
    let hog = "import time\nx = bytearray(600 << 20)\nwhile True:\n    for i in range(0, len(x), 4096): x[i] = 1\n    time.sleep(0.01)";
    let (note, took) = run(200, hog);
    println!("waiting for memory, after {took:?}: {note}");
    assert!(note.contains("AssCode stopped it") && took < Duration::from_secs(60), "{note}");
}
