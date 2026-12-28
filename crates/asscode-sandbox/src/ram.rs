//! Bound the whole sandbox, including private tmpfs pages, before starting a build or VM.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    process::Command,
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
    pub fn memory_mib(self) -> (u64, u64, u64) {
        match self {
            Self::Small => (768, 1024, 64),
            Self::Build | Self::Vm => (24 * 1024, 32 * 1024, 16 * 1024),
        }
    }

    /// Size limit of the private /tmp in bytes (a ceiling, not a reservation).
    pub fn tmp_bytes(self) -> u64 {
        match self {
            Self::Small => 8 << 30,
            Self::Build | Self::Vm => 24 << 30,
        }
    }

    pub(super) fn command(self) -> Result<(Command, File)> {
        // Match the native tools/ram slot. Overlay file locks don't cover other mounts, and
        // systemd can retain the previous unit name briefly after its last process exited.
        let runtime = format!("/run/user/{}", unsafe { libc::getuid() });
        let slot = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(format!("{runtime}/asscode-ram.lock"))
            .context("RAM jobs require a systemd user session")?;
        slot.try_lock().context("another RAM build or guest owns the slot")?;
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
        Ok((command, slot))
    }
}

#[test]
fn guests_get_every_thread_and_builds_leave_some() {
    let of = |all| [RamScope::Small, RamScope::Build, RamScope::Vm].map(|scope| scope.threads_of(all));
    assert_eq!((of(16), of(4), of(1)), ([2, 12, 16], [2, 3, 4], [1, 1, 1]));
}
