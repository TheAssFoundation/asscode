//! Commands on the owner's real desktop: no namespaces, no overlay, no syscall filter. This is the one place AssCode
//! runs a model's command without a boundary, and only when the owner has switched "desktop commands" on (the caller
//! checks that setting on every call). It exists for work the sandbox cannot do by design: starting the Unreal editor
//! through the machine's one-editor guard, applications that need the desktop session, runs longer than the sandbox
//! allows.
//!
//! The command runs as the owner, with the desktop session's own environment (what a command typed into a terminal
//! would have) and in a process group of its own. That group is ended as a whole when the time limit passes, when
//! the command returns or the job is cancelled. A pipe watcher also asks the group to end if the caller dies.
//! Programs that deliberately leave the process group are outside this supervision.

use crate::{OUTPUT_LIMIT, Output};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{fs::OpenOptionsExt, process::CommandExt, process::ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// The longest a desktop command may run: a day (a soak test such as an eight-hour editor run fits).
pub const DESKTOP_MAX_SECONDS: u64 = 24 * 3600;
/// After the group was asked to end, how long it gets before it is killed.
const GRACE: Duration = Duration::from_secs(8);
/// How long output is still collected after the command and its group have ended.
const DRAIN: Duration = Duration::from_secs(3);

pub struct Desktop<'a> {
    /// Where the command starts: the owner's folders' common parent, as in the sandbox.
    pub cwd: &'a Path,
    /// Everything the command prints goes to this file instead of being captured (background jobs).
    pub log: Option<&'a Path>,
}

/// Descriptor 3 is a pipe the caller holds open: it reads end-of-file when the caller is gone or done, and then the
/// whole group is ended. The command itself replaces this shell, so it is the group's leader with ordinary signals.
const WRAPPER: &str = r#"( { : <&3; } 2>/dev/null || exit 0; read -r _ <&3; kill -TERM -- "-$$" ) 2>/dev/null &
exec 3<&-
exec /usr/bin/bash --noprofile --norc -c "$1""#;

/// Start `script` in its own process group. The returned descriptor is the caller's end of the pipe described above:
/// dropping it ends the group.
fn spawn(desktop: &Desktop<'_>, script: &str) -> Result<(Child, OwnedFd)> {
    let mut ends = [0; 2];
    ensure!(unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } == 0, "could not create a pipe");
    let (reading, writing) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    let mut command = Command::new("/usr/bin/bash");
    command
        .env_clear()
        .envs(session_environment())
        .args(["--noprofile", "--norc", "-c", WRAPPER, "asscode-desktop", script])
        .current_dir(desktop.cwd)
        .stdin(Stdio::null())
        .process_group(0);
    match desktop.log {
        Some(log) => {
            let file = OpenOptions::new().create(true).append(true).mode(0o600).open(log)?;
            command.stdout(file.try_clone()?).stderr(file);
        }
        None => {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
    }
    let source = reading.as_raw_fd();
    // Forked child: only async-signal-safe calls. The pipe becomes descriptor 3 and survives the exec (dup2 clears
    // close-on-exec, but does nothing when the pipe already is descriptor 3, so that case clears the flag itself).
    unsafe {
        command.pre_exec(move || {
            let moved = if source == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(source, 3) };
            if moved == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = crate::spawn::spawn(&mut command).context("could not start the command on the desktop")?;
    Ok((child, writing))
}

/// Leave the leader waitable until the last group signal. Its PID cannot be reused in the meantime.
fn exited(pid: u32) -> std::io::Result<bool> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    if unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { info.si_pid() } != 0)
}

/// The leader can exit before its workers. Only look at members of this still-reserved group; ignore zombies.
fn workers_left(leader: i32) -> std::io::Result<bool> {
    for entry in std::fs::read_dir("/proc")?.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
        if pid == leader || unsafe { libc::getpgid(pid) } != leader {
            continue;
        }
        if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat"))
            && stat.rsplit_once(") ").is_some_and(|(_, fields)| !fields.starts_with('Z'))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn end_group(child: &mut Child) -> std::io::Result<std::process::ExitStatus> {
    let leader = child.id() as i32;
    unsafe { libc::kill(-leader, libc::SIGTERM) };
    let asked = Instant::now();
    loop {
        if exited(child.id())? && !workers_left(leader)? {
            break;
        }
        if asked.elapsed() >= GRACE {
            unsafe { libc::kill(-leader, libc::SIGKILL) };
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    child.wait()
}

/// Run a command line on the owner's desktop (see the module text). The caller has checked the owner's setting.
pub fn run_on_desktop(desktop: &Desktop<'_>, script: &str, timeout: Duration) -> Result<Output> {
    run_on_desktop_until(desktop, script, timeout, || false)
}

/// The detached runner owns the child handle and handles stop requests itself, including during startup.
pub fn run_on_desktop_until(
    desktop: &Desktop<'_>,
    script: &str,
    timeout: Duration,
    mut stop: impl FnMut() -> bool,
) -> Result<Output> {
    ensure!(desktop.cwd.is_absolute() && desktop.cwd.is_dir(), "the folder to start in must exist");
    ensure!(script.len() <= 64 * 1024 && !script.contains('\0'), "command is too long or contains a NUL byte");
    ensure!(
        (Duration::from_millis(50)..=Duration::from_secs(DESKTOP_MAX_SECONDS)).contains(&timeout),
        "time limit out of range"
    );
    ensure!(!stop(), "stopped before launch");
    let (mut child, alive) = spawn(desktop, script)?;
    let readers: Vec<mpsc::Receiver<(String, bool)>> = [
        child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .map(|pipe| {
        let (send, receive) = mpsc::channel();
        if let Some(pipe) = pipe {
            thread::spawn(move || {
                let _ = send.send(collect_lossy(pipe));
            });
        } else {
            let _ = send.send((String::new(), false));
        }
        receive
    })
    .collect();
    let started = Instant::now();
    let mut timed_out = false;
    while !exited(child.id())? && !stop() {
        if started.elapsed() >= timeout {
            timed_out = true;
            break;
        }
        let interval = if desktop.log.is_some() { 100 } else { 10 };
        thread::sleep(Duration::from_millis(interval).min(timeout.saturating_sub(started.elapsed())));
    }
    let status = end_group(&mut child)?;
    drop(alive);
    // A process that left the group may still hold the output open: do not wait for it for ever.
    let mut output = readers.iter().map(|reader| reader.recv_timeout(DRAIN).unwrap_or((String::new(), true)));
    let (stdout, out_truncated) = output.next().unwrap_or_default();
    let (stderr, err_truncated) = output.next().unwrap_or_default();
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

fn collect_lossy(mut reader: impl Read) -> (String, bool) {
    let mut captured = Vec::new();
    let mut bytes = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut bytes) {
            Ok(0) | Err(_) => return (String::from_utf8_lossy(&captured).into_owned(), truncated),
            Ok(read) => {
                let take = read.min(OUTPUT_LIMIT - captured.len());
                captured.extend_from_slice(&bytes[..take]);
                truncated |= take != read;
            }
        }
    }
}

/// The desktop session's environment as the user's service manager holds it (Plasma, GNOME and others copy the
/// session's variables there): display, runtime folder, session bus, PATH. The tool server's own environment is not
/// used: the model CLI that starts it passes on only a few variables, and may add its own.
fn session_environment() -> Vec<(OsString, OsString)> {
    let uid = unsafe { libc::getuid() };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| format!("/run/user/{uid}").into());
    let mut found: Vec<(OsString, OsString)> = Vec::new();
    let asked = Command::new("/usr/bin/systemctl")
        .args(["--user", "show-environment"])
        .env_clear()
        .env("XDG_RUNTIME_DIR", &runtime)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    if let Ok(mut child) = asked {
        let (send, receive) = mpsc::channel();
        let pipe = child.stdout.take();
        thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            let _ = send.send(text);
        });
        match receive.recv_timeout(Duration::from_secs(3)) {
            Ok(text) => found.extend(
                text.lines()
                    .filter(|line| line.split_once('=').is_some_and(|(key, _)| session_key(key)))
                    .filter_map(parse_variable),
            ),
            Err(_) => {
                let _ = child.kill();
            }
        }
        let _ = child.wait();
    }
    if found.is_empty() {
        // No service manager to ask: use only the session variables, never a provider's environment.
        found = std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(session_key)).collect();
    }
    let has = |found: &[(OsString, OsString)], name: &str| found.iter().any(|(key, _)| key == name);
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty()).unwrap_or_else(|| "/".into());
    let user = std::env::var_os("USER").unwrap_or_default();
    let bus = runtime.join("bus");
    for (name, value) in [
        ("HOME", Some(home)),
        ("USER", (!user.is_empty()).then(|| user.clone())),
        ("LOGNAME", (!user.is_empty()).then_some(user)),
        ("SHELL", Some("/usr/bin/bash".into())),
        ("PATH", Some("/usr/local/bin:/usr/bin:/bin".into())),
        ("LANG", Some("C.UTF-8".into())),
        ("XDG_RUNTIME_DIR", runtime.is_dir().then(|| runtime.clone().into_os_string())),
        (
            "DBUS_SESSION_BUS_ADDRESS",
            bus.exists().then(|| {
                let mut address = OsString::from("unix:path=");
                address.push(&bus);
                address
            }),
        ),
    ] {
        if let Some(value) = value
            && !has(&found, name)
        {
            found.push((name.into(), value));
        }
    }
    found
}

fn session_key(name: &str) -> bool {
    matches!(
        name,
        "HOME"
            | "USER"
            | "LOGNAME"
            | "PATH"
            | "SHELL"
            | "LANG"
            | "LANGUAGE"
            | "DISPLAY"
            | "WAYLAND_DISPLAY"
            | "XAUTHORITY"
            | "DBUS_SESSION_BUS_ADDRESS"
            | "DESKTOP_SESSION"
            | "QT_QPA_PLATFORM"
            | "GDK_BACKEND"
            | "XDG_RUNTIME_DIR"
            | "XDG_SESSION_TYPE"
            | "XDG_CURRENT_DESKTOP"
            | "KDE_SESSION_VERSION"
            | "XDG_SESSION_DESKTOP"
            | "XDG_CONFIG_HOME"
            | "XDG_DATA_HOME"
            | "XDG_STATE_HOME"
            | "XDG_CACHE_HOME"
            | "XDG_DATA_DIRS"
            | "XDG_CONFIG_DIRS"
            | "VK_DRIVER_FILES"
            | "VK_ICD_FILENAMES"
            | "VK_LAYER_PATH"
            | "DRI_PRIME"
            | "DOTNET_ROOT"
    ) || name.starts_with("LC_")
}

/// One line of `systemctl show-environment`: `NAME=value`, or `NAME=$'value'` with C-style escapes.
fn parse_variable(line: &str) -> Option<(OsString, OsString)> {
    let (name, value) = line.split_once('=')?;
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        return None;
    }
    let Some(quoted) = value.strip_prefix("$'").and_then(|rest| rest.strip_suffix('\'')) else {
        return Some((name.into(), value.into()));
    };
    let mut plain = String::new();
    let mut letters = quoted.chars();
    while let Some(letter) = letters.next() {
        if letter != '\\' {
            plain.push(letter);
            continue;
        }
        match letters.next()? {
            'n' => plain.push('\n'),
            't' => plain.push('\t'),
            'r' => plain.push('\r'),
            'x' => {
                let code: String = letters.by_ref().take(2).collect();
                plain.push(char::from(u8::from_str_radix(&code, 16).ok()?));
            }
            other => plain.push(other),
        }
    }
    Some((name.into(), plain.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here() -> Desktop<'static> {
        Desktop { cwd: Path::new("/tmp"), log: None }
    }

    #[test]
    fn runs_with_the_real_exit_status_and_both_streams() {
        let output = run_on_desktop(&here(), "echo out; echo err >&2; pwd; exit 3", Duration::from_secs(20)).unwrap();
        assert_eq!((output.code, output.timed_out), (Some(3), false));
        assert_eq!(output.stdout, "out\n/tmp\n");
        assert_eq!(output.stderr, "err\n");
        // Not a sandbox: the command sees the real process table (the test's own process is in it).
        let own = std::process::id();
        let seen = run_on_desktop(&here(), &format!("test -d /proc/{own} && echo there"), Duration::from_secs(20));
        assert_eq!(seen.unwrap().stdout, "there\n");
    }

    #[test]
    fn the_time_limit_ends_the_whole_group_and_nothing_is_left_behind() {
        // The processes the command starts carry this name, so the test finds exactly its own.
        let marker = format!("asscode-desktop-test-{}", std::process::id());
        let alive = || {
            std::fs::read_dir("/proc").unwrap().flatten().any(|entry| {
                std::fs::read(entry.path().join("cmdline")).is_ok_and(|line| line.starts_with(marker.as_bytes()))
            })
        };
        // A child of the command (not the shell itself) would outlive a plain kill of the shell; the group does not.
        let started = Instant::now();
        let script = format!("(exec -a {marker} sleep 300) & (exec -a {marker} sleep 300); echo never");
        let output = run_on_desktop(&here(), &script, Duration::from_millis(400)).unwrap();
        assert!(output.timed_out && started.elapsed() < Duration::from_secs(6), "{output:?}");
        assert!(!output.stdout.contains("never"), "{output:?}");
        thread::sleep(Duration::from_millis(200));
        assert!(!alive(), "the time limit left a process of the command running");
        // What a command leaves running in the background ends when it returns.
        let script = format!("(exec -a {marker} sleep 300) & sleep 0.2; echo back");
        let output = run_on_desktop(&here(), &script, Duration::from_secs(20)).unwrap();
        assert_eq!(output.stdout, "back\n");
        thread::sleep(Duration::from_millis(300));
        assert!(!alive(), "a background process outlived its command");
    }

    #[test]
    fn the_group_ends_when_the_caller_lets_go_and_output_can_go_to_a_log() {
        let dir = std::env::temp_dir().join(format!("asscode-desktop-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("output.log");
        let desktop = Desktop { cwd: Path::new("/tmp"), log: Some(&log) };
        let (mut child, alive) = spawn(&desktop, "echo started; sleep 300; echo never").unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "the command should still be running");
        // The caller going away closes its end of the pipe: the watcher ends the group.
        drop(alive);
        let asked = Instant::now();
        while child.try_wait().unwrap().is_none() && asked.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(child.try_wait().unwrap().is_some(), "the command outlived its caller");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "started\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn plasma_openers_receive_the_session_version() {
        // xdg-open falls back to KDE 3's kfmclient without this version.
        assert!(session_key("KDE_SESSION_VERSION"));
        assert!(!session_key("KDE_RANDOM_OVERRIDE"));
    }

    #[test]
    fn the_session_environment_is_a_desktop_not_a_model_cli() {
        let found = session_environment();
        let value = |name: &str| found.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
        assert!(
            value("HOME").is_some() && value("PATH").is_some_and(|path| path.to_string_lossy().contains("/usr/bin"))
        );
        assert!(value("PWD").is_none());
        assert!(!session_key("ASSCODE_MCP_HEADER_0_0") && !session_key("BASH_ENV"));
        assert_eq!(parse_variable("A=b c").unwrap().1, "b c");
        assert_eq!(parse_variable(r"A=$'one\ntwo\x41\'s'").unwrap().1, "one\ntwoA's");
        assert!(parse_variable("not a variable").is_none() && parse_variable("BAD NAME=x").is_none());
    }
}
