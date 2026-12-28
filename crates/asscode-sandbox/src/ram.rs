//! Bound the whole sandbox, including private tmpfs pages, before starting a build or VM.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RamScope {
    Small,
    Build,
    Vm,
}

// The user manager is contacted outside bwrap. The only shell source on the host is this fixed
// program. Model text stays a literal argument to the *inner* Bash. Check the live controller
// values before starting anything, and mount just this scope's accounting files read-only.
const ENTER: &str = r#"
cg=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
if [[ $(<"$cg/memory.high") != "$1" || $(<"$cg/memory.max") != "$2" ||
      $(<"$cg/memory.swap.max") != "$3" || $(<"$cg/cpu.max") != "$4 100000" ||
      $(<"$cg/cpu.weight") != 10 || $(<"$cg/io.weight") != 'default 10' ]]; then
    echo 'RAM sandbox: user cgroup did not apply the requested resource limits' >&2
    exit 1
fi
shift 4
exec /usr/bin/nice -n 15 /usr/bin/bwrap --ro-bind "$cg" /run/asscode-scope "$@"
"#;

impl RamScope {
    pub fn name(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Build => "build",
            Self::Vm => "vm",
        }
    }

    /// Processor threads the scope may use at once (CPUQuota, in whole threads).
    pub fn threads(self) -> u64 {
        self.threads_of(std::thread::available_parallelism().map_or(8, |all| all.get() as u64))
    }

    /// Of a computer with `all` threads: a guest may use every one, a build leaves a quarter for everything else (and
    /// keeps its memory use down). Both run at the lowest priority, so the desktop always comes first.
    fn threads_of(self, all: u64) -> u64 {
        match self {
            Self::Small => all.min(2),
            Self::Build => (all * 3 / 4).max(1),
            Self::Vm => all,
        }
    }

    /// MemoryHigh, MemoryMax and MemorySwapMax in MiB. Files in the private /tmp count too, so a build scope must
    /// hold a whole build tree: the build slows down at "high" and only the scope is stopped at "max".
    /// A small scope has no slowing-down zone: between "high" and "max" a command only waits for memory (28 Dec
    /// 2026: 15 minutes of it at 768 of 1024 MiB), so what does not fit ends at once. These are ceilings, not
    /// reservations: an idle scope costs nothing.
    pub fn memory_mib(self) -> (u64, u64, u64) {
        match self {
            Self::Small => (4096, 4096, 64),
            Self::Build | Self::Vm => (24 * 1024, 32 * 1024, 16 * 1024),
        }
    }

    /// Size limit of the private /tmp in bytes (a ceiling, not a reservation). Never more than the scope's memory:
    /// its files are memory.
    pub fn tmp_bytes(self) -> u64 {
        match self {
            Self::Small => 2 << 30,
            Self::Build | Self::Vm => 24 << 30,
        }
    }

    /// The file whose lock is this scope's slot. A build and a guest share one (two at once would pass the memory
    /// set aside for them; it is also the native tools/ram slot); small scopes, 2 threads and 4 GiB, have their own.
    fn slot_name(self) -> &'static str {
        match self {
            Self::Small => "asscode-ram-small.lock",
            Self::Build | Self::Vm => "asscode-ram.lock",
        }
    }

    /// `wait`: how long to stand in line for the slot. Also returns how long it took to get it.
    pub(super) fn command(self, wait: Duration) -> Result<(Command, File, Duration)> {
        // Overlay file locks don't cover other mounts, and systemd can retain the previous unit name briefly after
        // its last process exited: the slot is a lock of its own.
        let runtime = format!("/run/user/{}", unsafe { libc::getuid() });
        let (slot, waited) = take_slot(Path::new(&runtime), self.slot_name(), wait)
            .with_context(|| format!("no RAM slot for ram_scope \"{}\"", self.name()))?;
        let (high, max, swap) = self.memory_mib();
        let cpu = self.threads() * 100;
        let mut command = Command::new("/usr/bin/systemd-run");
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_RUNTIME_DIR", runtime)
            .args([
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--description=AssCode RAM sandbox",
                "--expand-environment=no",
                "-p",
                "CPUWeight=10",
                "-p",
                "IOWeight=10",
            ])
            .args(["-p", &format!("MemoryHigh={high}M"), "-p", &format!("MemoryMax={max}M")])
            .args(["-p", &format!("MemorySwapMax={swap}M"), "-p", &format!("CPUQuota={cpu}%")])
            .args(["/usr/bin/bash", "--noprofile", "--norc", "-euc", ENTER, "asscode-ram"])
            .args([high, max, swap].map(|mib| (mib << 20).to_string()))
            .arg((cpu * 1000).to_string());
        Ok((command, slot, waited))
    }
}

/// Stand in line for a slot: first come, first served. Each waiter puts a ticket (time and process) into a folder
/// beside the lock; only the oldest ticket whose process is still alive may take the lock, so a newcomer never slips
/// in front of one who has waited. Until 1.0.43 the second caller was refused at once ("another RAM build or guest
/// owns the slot"), which on 28 Dec 2026 shut every chat out of RAM sandboxes for the six hours of one render.
fn take_slot(runtime: &Path, name: &str, wait: Duration) -> Result<(File, Duration)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let slot = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(runtime.join(name))
        .context("RAM jobs require a systemd user session")?;
    let line = runtime.join(format!("{name}.queue"));
    fs::create_dir_all(&line)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let pid = std::process::id();
    let nth = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ticket = line.join(format!("{now:032}-{pid}-{nth}"));
    fs::write(&ticket, [])?;
    struct Ticket(std::path::PathBuf);
    impl Drop for Ticket {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let ticket = Ticket(ticket);
    let started = Instant::now();
    loop {
        // Who is in front? Tickets of processes that are gone are thrown away.
        let mut first = true;
        for entry in fs::read_dir(&line)?.flatten() {
            let other = entry.file_name();
            let other = other.to_string_lossy();
            if *other >= *ticket.0.file_name().unwrap_or_default().to_string_lossy() {
                continue;
            }
            let alive = other.split('-').nth(1).is_some_and(|pid| Path::new("/proc").join(pid).exists());
            if alive {
                first = false;
            } else {
                let _ = fs::remove_file(entry.path());
            }
        }
        if first && slot.try_lock().is_ok() {
            return Ok((slot, started.elapsed()));
        }
        if started.elapsed() >= wait {
            anyhow::bail!(
                "another RAM {} has held the slot for the {} s this command waited in line. Start it with background: \
                 true to keep waiting without holding up the chat, or do other work first",
                if name.contains("small") { "check" } else { "build or guest" },
                wait.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn ram_commands_wait_in_line_instead_of_being_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let runtime = dir.path();
    let (build, small) = (RamScope::Build.slot_name(), RamScope::Small.slot_name());
    assert_eq!(build, RamScope::Vm.slot_name(), "a build and a guest never run together");
    let long = Duration::from_secs(20);
    // A small check does not wait for a build.
    let (held, waited) = take_slot(runtime, build, long)?;
    assert!(waited < Duration::from_secs(1) && take_slot(runtime, small, Duration::ZERO).is_ok());
    // Two more builds stand in line and get the slot in the order they asked, none refused.
    let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let waiters: Vec<_> = (1..=2)
        .map(|n| {
            let (runtime, order) = (runtime.to_path_buf(), order.clone());
            let waiter = std::thread::spawn(move || {
                let (slot, waited) = take_slot(&runtime, build, long).expect("waits, is not refused");
                order.lock().unwrap().push(n);
                std::thread::sleep(Duration::from_millis(300));
                drop(slot);
                waited
            });
            std::thread::sleep(Duration::from_millis(250));
            waiter
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    assert!(order.lock().unwrap().is_empty(), "both wait while the first build runs");
    drop(held);
    let waited: Vec<Duration> = waiters.into_iter().map(|waiter| waiter.join().unwrap()).collect();
    assert_eq!(*order.lock().unwrap(), [1, 2]);
    assert!(waited[0] >= Duration::from_millis(700) && waited[1] > waited[0], "{waited:?}");
    // Waiting has an end, and the refusal says what to do.
    let _held = take_slot(runtime, build, long)?;
    let refused = take_slot(runtime, build, Duration::from_millis(300)).unwrap_err().to_string();
    assert!(refused.contains("waited in line") && refused.contains("background: true"), "{refused}");
    // A ticket left by a process that is gone holds nobody up.
    fs::write(runtime.join(format!("{small}.queue")).join(format!("{:032}-4194999-0", 1)), [])?;
    assert!(take_slot(runtime, small, Duration::ZERO).is_ok());
    assert_eq!(fs::read_dir(runtime.join(format!("{small}.queue")))?.count(), 0);
    Ok(())
}

#[test]
fn a_private_tmp_fits_in_its_scopes_memory() {
    for scope in [RamScope::Small, RamScope::Build, RamScope::Vm] {
        let (high, max, _) = scope.memory_mib();
        assert!(high <= max && scope.tmp_bytes() <= max << 20, "{}", scope.name());
    }
    let (high, max, _) = RamScope::Small.memory_mib();
    assert_eq!(high, max, "a small scope ends what does not fit instead of making it wait");
}

#[test]
fn guests_get_every_thread_and_builds_leave_some() {
    let of = |all| [RamScope::Small, RamScope::Build, RamScope::Vm].map(|scope| scope.threads_of(all));
    assert_eq!((of(16), of(4), of(1)), ([2, 12, 16], [2, 3, 4], [1, 1, 1]));
}
