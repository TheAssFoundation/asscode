//! Linux execution boundary. Candidate processes never receive writable host mounts. The one exception is `desktop`:
//! a command on the owner's real desktop, with no boundary at all, for when the owner has switched that on.

mod desktop;
mod memory;
mod ram;
pub mod spawn;
pub use desktop::{DESKTOP_MAX_SECONDS, Desktop, run_on_desktop, run_on_desktop_until};
pub use ram::RamScope;

use anyhow::{Context, Result, ensure};
use rustix::fs::{self, MemfdFlags, Mode, OFlags};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::{process::CommandExt, process::ExitStatusExt},
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: usize = 256 * 1024;
const INPUT_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct Request<'a> {
    pub workspace: &'a Path,
    pub inputs: &'a [PathBuf],
    pub program: &'a Path,
    pub args: &'a [String],
    pub timeout: Duration,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub output_truncated: bool,
    /// What AssCode itself has to say about the run (a RAM sandbox's memory limit); empty when nothing.
    pub note: String,
}

impl Output {
    pub fn success(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }
}

pub fn run(request: &Request<'_>) -> Result<Output> {
    ensure!(
        request.program.is_absolute()
            && request.program.starts_with("/usr")
            && request.program.components().all(|part| !matches!(part, Component::ParentDir)),
        "candidate executable must be an absolute path under /usr"
    );
    ensure!(
        (Duration::from_millis(50)..=Duration::from_secs(600)).contains(&request.timeout),
        "sandbox timeout out of range"
    );
    ensure!(request.inputs.len() <= 64, "too many sandbox inputs");
    let filter = filter()?;
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut remaining = INPUT_LIMIT;
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .args([
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--size",
            "33554432",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/workspace",
            "--chdir",
            "/workspace",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "LC_ALL",
            "C",
            "--seccomp",
        ])
        .arg(filter.as_raw_fd().to_string());
    for name in request.inputs {
        ensure!(seen.insert(name), "duplicate sandbox input");
        let (file, bytes) = snapshot(request.workspace, name, remaining)?;
        remaining -= bytes;
        command.arg("--ro-bind-data").arg(file.as_raw_fd().to_string()).arg(Path::new("/workspace").join(name));
        files.push(file);
    }
    command
        .args(["--remount-ro", "/", "--"])
        .arg(request.program)
        .args(request.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let fds: Vec<_> = std::iter::once(&filter).chain(&files).map(AsRawFd::as_raw_fd).collect();
    // Forked child: only call async-signal-safe functions here. The parent keeps
    // descriptors CLOEXEC so other concurrently launched jobs never inherit them.
    unsafe {
        command.pre_exec(move || {
            for &fd in &fds {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let mut child = spawn::spawn(&mut command).context("could not start kernel sandbox")?;
    let stdout = child.stdout.take().context("missing candidate stdout")?;
    let stderr = child.stderr.take().context("missing candidate stderr")?;
    let out = thread::spawn(move || collect(stdout));
    let err = thread::spawn(move || collect(stderr));
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= request.timeout {
            timed_out = true;
            // Bubblewrap holds the outer process and a private PID namespace.
            // Its death signal tears down the namespace, including descendants.
            child.kill()?;
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let (stdout, out_truncated) = out.join().map_err(|_| anyhow::anyhow!("stdout reader panicked"))??;
    let (stderr, err_truncated) = err.join().map_err(|_| anyhow::anyhow!("stderr reader panicked"))??;
    Ok(Output {
        code: status.code(),
        signal: status.signal(),
        timed_out,
        stdout,
        stderr,
        output_truncated: out_truncated || err_truncated,
        note: String::new(),
    })
}

/// One of the owner's folders in the sandbox, at `/workspace/<at>`: an overlay with `lower` (the real folder)
/// read-only underneath and writes in `upper` (which the caller inspects afterwards; `work` is the overlay's scratch
/// folder on the same filesystem), or, for a read-only folder, the real folder mounted read-only.
pub struct Layer<'a> {
    pub lower: &'a Path,
    pub upper: &'a Path,
    pub work: &'a Path,
    /// Where it appears, relative to /workspace (empty: /workspace itself, when there is one folder).
    pub at: &'a Path,
    pub read_only: bool,
    /// A layer of overlay whiteouts put over `lower`: the paths it names are simply not there (hidden files and folders
    /// are left out of listings, not just emptied).
    pub mask: Option<&'a Path>,
}

/// The owner's folders for a shell command, each a `Layer`, mounted at their real paths under `root` (the folders'
/// common parent; `/workspace` is a link to it). Nothing else under `root` is there.
pub struct Overlay<'a> {
    pub root: &'a Path,
    pub layers: &'a [Layer<'a>],
    /// Workspace-relative folders and files hidden in the sandbox (protected paths, the owner's hidden list, secrets).
    pub hidden_dirs: &'a [PathBuf],
    pub hidden_files: &'a [PathBuf],
    /// Absolute host paths visible read-only at the same place (toolchains, an engine install).
    pub read_only: &'a [PathBuf],
    /// The owner switched network access on in AssCode's settings: share the host network and allow sockets.
    pub network: bool,
    /// The owner switched GPU access on: the GPU device nodes (/dev/dri, and /dev/kfd for HIP), a read-only /sys (Mesa
    /// reads the card's details there) and the ROCm runtime in /opt/rocm (Blender Cycles on AMD).
    pub gpu: bool,
    /// A resource-limited build or guest sandbox. Only the owner-authorized VM mode gets /dev/kvm.
    pub ram_scope: Option<RamScope>,
    /// A writable folder at /asscode-log (a background job's output log), if any.
    pub log_dir: Option<&'a Path>,
    /// A network of its own with only loopback (127.0.0.1): programs may listen and connect to each other, nothing
    /// reaches the machine's network or the internet, whatever the network setting says.
    pub loopback: bool,
    /// A folder in RAM that outlives the call, at /ram (build output a later call of the same chat or job reuses).
    pub ram_dir: Option<&'a Path>,
    /// A folder on a drive that outlives a restart, at /scratch (results and small builds; the owner's scratch folder).
    pub scratch_dir: Option<&'a Path>,
}

/// A shell command over the workspace overlay. Same isolation as `run`: no network (its own namespace plus a
/// seccomp filter on sockets), read-only /usr, private /tmp, no home, all capabilities dropped, its own PID namespace
/// torn down with it. The real workspace is never written: every change lands in `upper`.
pub fn run_shell(overlay: &Overlay<'_>, script: &str, timeout: Duration) -> Result<Output> {
    // The kernel lets go of an ended command's overlay a moment after the command itself is gone. A command that
    // starts in that moment on the same writable layer is refused before its script runs, so trying again is safe.
    let give_up = Instant::now() + BUSY_WAIT.min(timeout);
    let mut pause = Duration::from_millis(20);
    loop {
        let output = run_shell_once(overlay, script, timeout)?;
        if !still_busy(&output) || Instant::now() + pause >= give_up {
            return Ok(output);
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(500));
    }
}

/// How long a sandbox waits for the overlay of the command before it.
const BUSY_WAIT: Duration = Duration::from_secs(20);

/// Whether bwrap itself could not mount an overlay because its writable layer is still in use. Then nothing of the
/// script ran: bwrap mounts everything before it starts the shell. A script that prints the same words prints more
/// than this one line, or ends with something else than bwrap's status 1, or writes to stdout.
fn still_busy(output: &Output) -> bool {
    let line = output.stderr.trim_end();
    output.code == Some(1)
        && !output.timed_out
        && output.stdout.is_empty()
        && !line.contains('\n')
        && line.starts_with("bwrap: Can't make overlay mount on ")
        && line.ends_with(": Device or resource busy")
}

/// Refuse a request that cannot be run as asked, before anything is started or waited for.
fn check_request(overlay: &Overlay<'_>, script: &str, timeout: Duration) -> Result<()> {
    ensure!(!overlay.layers.is_empty() && overlay.layers.len() <= 64, "between 1 and 64 folders");
    ensure!(overlay.root.is_absolute(), "the folders' place must be an absolute folder");
    // The owner's folders may be anywhere (their common parent is / as soon as one is outside the home folder). The
    // only places a folder cannot be mounted are the ones the sandbox itself is made of: a folder that is, or
    // contains, the sandbox's own system folders would replace them, and /proc and /dev are made fresh.
    for layer in overlay.layers {
        let at = overlay.root.join(layer.at);
        for system in ["/usr", "/etc", "/proc", "/dev", "/tmp", "/bin", "/lib", "/lib64", "/sbin"] {
            ensure!(
                !Path::new(system).starts_with(&at),
                "{} cannot be shown in the sandbox: it would replace the sandbox's own {system}",
                at.display()
            );
        }
        // A folder inside /tmp is fine (it is mounted onto the sandbox's fresh /tmp); /proc and /dev are not files.
        for fresh in ["/proc", "/dev"] {
            ensure!(!at.starts_with(fresh), "{} cannot be shown in the sandbox: {fresh} is made fresh", at.display());
        }
    }
    for layer in overlay.layers {
        for path in [layer.lower, layer.upper, layer.work] {
            ensure!(path.is_absolute() && path.is_dir(), "overlay folders must exist and be absolute");
        }
        ensure!(layer.at.components().all(|part| matches!(part, Component::Normal(_))), "bad folder location");
        ensure!(
            !layer.at.as_os_str().is_empty() || overlay.layers.len() == 1,
            "only a single folder can be /workspace itself"
        );
    }
    ensure!(script.len() <= 64 * 1024 && !script.contains('\0'), "command is too long or contains a NUL byte");
    ensure!(
        (Duration::from_millis(50)..=Duration::from_secs(6 * 3600)).contains(&timeout),
        "sandbox timeout out of range"
    );
    ensure!(overlay.hidden_dirs.len() + overlay.hidden_files.len() <= 4096, "too many hidden paths");
    Ok(())
}

/// The sandbox's own system: isolation, system folders, /tmp, and the RAM, scratch and network parts asked for.
fn add_system(command: &mut Command, overlay: &Overlay<'_>) -> Result<()> {
    command.args([
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--symlink",
        "usr/bin",
        "/sbin",
        "--ro-bind-try",
        "/etc/ssl",
        "/etc/ssl",
        "--ro-bind-try",
        "/etc/ca-certificates",
        "/etc/ca-certificates",
        "--ro-bind-try",
        "/etc/ld.so.cache",
        "/etc/ld.so.cache",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--size",
    ]);
    command.arg(overlay.ram_scope.map_or(268_435_456, RamScope::tmp_bytes).to_string()).args(["--tmpfs", "/tmp"]);
    if let Some(scope) = overlay.ram_scope {
        command.args(["--dir", "/tmp/asscode", "--setenv", "ASSCODE_RAM_SCOPE", scope.name()]);
        // Builds go to RAM, never into the workspace overlay on the drive, and start as many jobs as the scope
        // has threads (the programs would otherwise count every thread of the machine).
        let jobs = scope.threads().to_string();
        if overlay.ram_dir.is_none() {
            command.args(["--setenv", "CARGO_TARGET_DIR", "/tmp/asscode/cargo-target"]);
        }
        command.args(["--setenv", "CARGO_BUILD_JOBS", &jobs, "--setenv", "CMAKE_BUILD_PARALLEL_LEVEL", &jobs]);
        command.args(["--setenv", "MAKEFLAGS", &format!("-j{jobs}"), "--setenv", "ASSCODE_JOBS", &jobs]);
        if scope == RamScope::Vm {
            // A VM request must fail rather than silently dropping to emulation.
            command.args(["--dev-bind", "/dev/kvm", "/dev/kvm"]);
        }
    }
    if let Some(ram) = overlay.ram_dir {
        ensure!(ram.is_absolute() && ram.is_dir(), "the RAM folder must exist");
        // Build output never lands in the owner's folders on the drive, in any sandbox, and the next call finds it.
        command.arg("--bind").arg(ram).arg("/ram");
        // Where the same folder is on the desktop: a finished package leaves RAM by a copy from there.
        command.arg("--setenv").arg("ASSCODE_RAM_HOST").arg(ram);
        command.args(["--setenv", "ASSCODE_RAM", "/ram", "--setenv", "CARGO_TARGET_DIR", "/ram/cargo-target"]);
    }
    if let Some(scratch) = overlay.scratch_dir {
        ensure!(scratch.is_absolute() && scratch.is_dir(), "the scratch folder must exist");
        command.arg("--bind").arg(scratch).arg("/scratch");
        command.arg("--setenv").arg("ASSCODE_SCRATCH_HOST").arg(scratch);
        command.args(["--setenv", "ASSCODE_SCRATCH", "/scratch"]);
    }
    if overlay.network && !overlay.loopback {
        command.args([
            "--share-net",
            "--ro-bind-try",
            "/etc/resolv.conf",
            "/etc/resolv.conf",
            "--ro-bind-try",
            "/etc/hosts",
            "/etc/hosts",
            "--ro-bind-try",
            "/etc/nsswitch.conf",
            "/etc/nsswitch.conf",
            "--ro-bind-try",
            "/etc/gai.conf",
            "/etc/gai.conf",
        ]);
    }
    Ok(())
}

/// The owner's folders as the sandbox sees them, what is hidden in them, and the log folder.
fn add_folders(command: &mut Command, overlay: &Overlay<'_>) -> Result<()> {
    for path in overlay.read_only {
        ensure!(path.is_absolute(), "read-only paths must be absolute");
        command.arg("--ro-bind-try").arg(path).arg(path);
    }
    // The folders at their real paths (scripts, project files and logs with absolute paths keep working); their common
    // parent holds nothing else. /workspace is a link to it.
    if overlay.root != Path::new("/") {
        command.arg("--dir").arg(overlay.root);
    }
    for layer in overlay.layers {
        let at = overlay.root.join(layer.at);
        match (layer.read_only, layer.mask) {
            (true, None) => {
                command.arg("--ro-bind").arg(layer.lower).arg(&at);
            }
            (true, Some(mask)) => {
                command
                    .arg("--overlay-src")
                    .arg(layer.lower)
                    .arg("--overlay-src")
                    .arg(mask)
                    .arg("--ro-overlay")
                    .arg(&at);
            }
            (false, None) => {
                command
                    .arg("--overlay-src")
                    .arg(layer.lower)
                    .arg("--overlay")
                    .arg(layer.upper)
                    .arg(layer.work)
                    .arg(&at);
            }
            (false, Some(mask)) => {
                command
                    .arg("--overlay-src")
                    .arg(layer.lower)
                    .arg("--overlay-src")
                    .arg(mask)
                    .arg("--overlay")
                    .arg(layer.upper)
                    .arg(layer.work)
                    .arg(&at);
            }
        }
    }
    for dir in overlay.hidden_dirs {
        ensure!(
            dir.is_relative() && dir.components().all(|part| matches!(part, Component::Normal(_))),
            "bad hidden path"
        );
        command.arg("--tmpfs").arg(overlay.root.join(dir));
    }
    for file in overlay.hidden_files {
        ensure!(
            file.is_relative() && file.components().all(|part| matches!(part, Component::Normal(_))),
            "bad hidden path"
        );
        command.arg("--ro-bind").arg("/dev/null").arg(overlay.root.join(file));
    }
    if let Some(log) = overlay.log_dir {
        ensure!(log.is_absolute() && log.is_dir(), "the log folder must exist");
        command.arg("--bind").arg(log).arg("/asscode-log");
    }
    Ok(())
}

fn run_shell_once(overlay: &Overlay<'_>, script: &str, timeout: Duration) -> Result<Output> {
    check_request(overlay, script, timeout)?;
    let filter = if overlay.loopback {
        // Its own network namespace: sockets and listening reach nothing but the sandbox itself.
        build_filter(false, false)?
    } else if overlay.network {
        filter_allowing_network()?
    } else {
        filter()?
    };
    // The runner owns the slot until it reaps the job, including on timeout and cancellation.
    // A taken slot is waited for, first come first served: ten minutes, or as long as the command itself may run
    // (a background job with hours to go stands in line for hours). The time limit starts when it runs.
    let (mut command, _ram_slot, waited) = match overlay.ram_scope {
        Some(scope) => {
            let (command, slot, waited) = scope.command(timeout.max(Duration::from_secs(600)))?;
            (command, Some(slot), waited)
        }
        None => {
            let mut command = Command::new("/usr/bin/bwrap");
            command.env_clear();
            (command, None, Duration::ZERO)
        }
    };
    add_system(&mut command, overlay)?;
    // A sandbox user in /etc/passwd and /etc/group (programs such as Blender look the current user up and crash when
    // it is missing); invented entries, nothing from the real files.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let passwd = memory_file(&format!(
        "root:x:0:0:root:/root:/usr/bin/bash\nuser:x:{uid}:{gid}:AssCode sandbox:/tmp:/usr/bin/bash\n"
    ))?;
    let group = memory_file(&format!("root:x:0:\nuser:x:{gid}:\n"))?;
    command.arg("--ro-bind-data").arg(passwd.as_raw_fd().to_string()).arg("/etc/passwd");
    command.arg("--ro-bind-data").arg(group.as_raw_fd().to_string()).arg("/etc/group");
    // Always: the CPU layout (Blender and other hwloc/OpenMP programs crash without it) and a private runtime folder.
    command.args([
        "--ro-bind-try",
        "/sys/devices/system/cpu",
        "/sys/devices/system/cpu",
        "--dir",
        "/tmp/runtime",
        "--chmod",
        "0700",
        "/tmp/runtime",
    ]);
    if overlay.gpu {
        command.args([
            "--dev-bind-try",
            "/dev/dri",
            "/dev/dri",
            "--dev-bind-try",
            "/dev/kfd",
            "/dev/kfd",
            "--ro-bind-try",
            "/sys",
            "/sys",
            "--ro-bind-try",
            "/opt/rocm",
            "/opt/rocm",
        ]);
    }
    add_folders(&mut command, overlay)?;
    command.arg("--symlink").arg(overlay.root).arg("/workspace");
    command.arg("--chdir").arg(overlay.root);
    command
        .args([
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "XDG_RUNTIME_DIR",
            "/tmp/runtime",
            "--setenv",
            "PATH",
            "/usr/local/bin:/usr/bin:/bin",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--setenv",
            "TERM",
            "dumb",
            "--setenv",
            "GIT_CONFIG_NOSYSTEM",
            "1",
            "--seccomp",
        ])
        .arg(filter.as_raw_fd().to_string())
        .args(["--remount-ro", "/", "--", "/usr/bin/bash", "--noprofile", "--norc", "-c"])
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let fd = filter.as_raw_fd();
    let inherited = [passwd.as_raw_fd(), group.as_raw_fd()];
    unsafe {
        command.pre_exec(move || {
            for descriptor in std::iter::once(fd).chain(inherited) {
                if libc::fcntl(descriptor, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let mut child = spawn::spawn(&mut command).context("could not start kernel sandbox")?;
    let stdout = child.stdout.take().context("missing shell stdout")?;
    let stderr = child.stderr.take().context("missing shell stderr")?;
    let out = thread::spawn(move || collect(stdout));
    let err = thread::spawn(move || collect(stderr));
    let mut timed_out = false;
    // A RAM sandbox is watched at its memory limit: what the limit did is said in the result, and a small one that
    // only waits for memory is stopped instead of holding the machine up until its time limit.
    let mut watch = overlay.ram_scope.map(|scope| memory::Watch::new(scope, child.id()));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            child.kill()?;
            break child.wait()?;
        }
        if watch.as_mut().is_some_and(memory::Watch::stuck) {
            child.kill()?;
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(5));
    };
    if let Some(watch) = watch.as_mut() {
        watch.look();
    }
    let (stdout, out_truncated) = out.join().map_err(|_| anyhow::anyhow!("stdout reader panicked"))??;
    let (stderr, err_truncated) = err.join().map_err(|_| anyhow::anyhow!("stderr reader panicked"))??;
    Ok(Output {
        code: status.code(),
        signal: status.signal(),
        timed_out,
        stdout,
        stderr,
        output_truncated: out_truncated || err_truncated,
        note: {
            let mut note = watch.map(|watch| watch.note()).unwrap_or_default();
            if waited >= Duration::from_secs(2) {
                let line = if note.is_empty() { "" } else { "\n" };
                note = format!(
                    "[AssCode] It waited {} s in line for the RAM slot (another RAM sandbox was running); its time \
                     limit began after that.{line}{note}",
                    waited.as_secs()
                );
            }
            note
        },
    })
}

fn collect(mut reader: impl Read) -> std::io::Result<(String, bool)> {
    let mut captured = Vec::new();
    let mut bytes = [0u8; 8192];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut bytes)?;
        if read == 0 {
            return Ok((String::from_utf8_lossy(&captured).into_owned(), truncated));
        }
        let take = read.min(OUTPUT_LIMIT - captured.len());
        captured.extend_from_slice(&bytes[..take]);
        truncated |= take != read;
    }
}

fn snapshot(root: &Path, name: &Path, remaining: u64) -> Result<(File, u64)> {
    ensure!(
        !name.as_os_str().is_empty()
            && name.components().all(|piece| matches!(piece,
            Component::Normal(part) if part != ".git" && part != ".asscode")),
        "sandbox input must be a workspace-relative path outside control directories"
    );
    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = fs::open(root, directory_flags, Mode::empty())?;
    let parent = name.parent().context("missing sandbox input parent")?;
    for component in parent {
        directory = fs::openat(&directory, component, directory_flags, Mode::empty())?;
    }
    let source = fs::openat(
        &directory,
        name.file_name().context("missing sandbox input basename")?,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("sandbox input cannot be opened without following links")?;
    let source = File::from(source);
    let info = source.metadata()?;
    // The file was opened by name without following links and is copied from this descriptor, so its other names
    // (hard links) change nothing about what is read.
    ensure!(info.is_file() && info.len() <= remaining, "sandbox input is not a bounded regular file");
    let mut contents = Vec::new();
    source.take(remaining + 1).read_to_end(&mut contents)?;
    ensure!(contents.len() as u64 <= remaining, "sandbox inputs exceed snapshot limit");
    Ok((memfd("asscode-input", &contents)?, contents.len() as u64))
}

fn memfd(name: &str, bytes: &[u8]) -> Result<File> {
    let descriptor = fs::memfd_create(name, MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
    let mut file = File::from(descriptor);
    file.write_all(bytes)?;
    fs::fcntl_add_seals(
        &file,
        fs::SealFlags::WRITE | fs::SealFlags::GROW | fs::SealFlags::SHRINK | fs::SealFlags::SEAL,
    )?;
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

fn filter() -> Result<File> {
    build_filter(true, true)
}

/// The same filter without the socket rules, for commands the owner allowed onto the network.
fn filter_allowing_network() -> Result<File> {
    build_filter(false, true)
}

fn build_filter(deny_network: bool, deny_listen: bool) -> Result<File> {
    // seccomp_data starts with syscall number at byte 0 and audit arch at byte 4.
    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xc000_00b7;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    compile_error!("AssCode seccomp supports native x86_64 and aarch64 Linux");

    let mut instructions = Vec::new();
    let mut instruction = |code: u16, jt: u8, jf: u8, value: u32| {
        instructions.extend(code.to_ne_bytes());
        instructions.extend([jt, jf]);
        instructions.extend(value.to_ne_bytes());
    };
    const LD_WORD_ABSOLUTE: u16 = 0x20;
    const JUMP_EQUAL: u16 = 0x15;
    const JUMP_BITS_SET: u16 = 0x45;
    const RETURN: u16 = 0x06;
    const KILL: u32 = 0x8000_0000;
    const ALLOW: u32 = 0x7fff_0000;
    const DENY: u32 = 0x0005_0000 | libc::EPERM as u32;
    instruction(LD_WORD_ABSOLUTE, 0, 0, 4);
    instruction(JUMP_EQUAL, 1, 0, AUDIT_ARCH);
    instruction(RETURN, 0, 0, KILL);
    instruction(LD_WORD_ABSOLUTE, 0, 0, 0);
    #[cfg(target_arch = "x86_64")]
    {
        // The x32 ABI shares AUDIT_ARCH_X86_64 but has a different syscall index.
        instruction(JUMP_BITS_SET, 0, 1, 0x4000_0000);
        instruction(RETURN, 0, 0, KILL);
    }
    // listen() stays blocked on the machine's own network even with network on: commands may connect out, never
    // serve there. In a network of its own (loopback only) listening is allowed.
    let network = [libc::SYS_socket, libc::SYS_bind, libc::SYS_connect];
    let listen = [libc::SYS_listen];
    for number in
        network.into_iter().filter(|_| deny_network).chain(listen.into_iter().filter(|_| deny_listen)).chain([
            libc::SYS_io_uring_setup,
            libc::SYS_io_uring_enter,
            libc::SYS_io_uring_register,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_open_by_handle_at,
            libc::SYS_bpf,
        ])
    {
        instruction(JUMP_EQUAL, 0, 1, number as u32);
        instruction(RETURN, 0, 0, DENY);
    }
    instruction(RETURN, 0, 0, ALLOW);
    memfd("asscode-seccomp", &instructions)
}

/// Contents for --ro-bind-data: an anonymous in-memory file, rewound, closed on exec until bwrap is started.
fn memory_file(contents: &str) -> Result<std::fs::File> {
    use std::io::{Seek, Write};
    let fd = unsafe { libc::memfd_create(c"asscode-sandbox".as_ptr(), libc::MFD_CLOEXEC) };
    ensure!(fd >= 0, "could not create an in-memory file: {}", std::io::Error::last_os_error());
    let mut file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    file.write_all(contents.as_bytes())?;
    file.rewind()?;
    Ok(file)
}

#[cfg(test)]
mod busy_tests {
    use super::*;

    #[test]
    fn only_a_refused_mount_is_tried_again() {
        let output = |code, stdout: &str, stderr: &str| Output {
            code: Some(code),
            signal: None,
            timed_out: false,
            stdout: stdout.into(),
            stderr: stderr.into(),
            output_truncated: false,
            note: String::new(),
        };
        let refused = "bwrap: Can't make overlay mount on (null) with options upperdir=/proc/self/fd/6: Device or resource busy\n";
        assert!(still_busy(&output(1, "", refused)));
        // A command that ran is never run twice, whatever it says.
        assert!(!still_busy(&output(1, "did something\n", refused)));
        assert!(!still_busy(&output(1, "", &format!("made a change\n{refused}"))));
        assert!(!still_busy(&output(0, "", refused)));
        assert!(!still_busy(&output(1, "", "cp: Device or resource busy\n")));
    }
}
