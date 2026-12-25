//! Child processes for the provider CLIs: absolute executables, a cleared environment (no API keys inherited),
//! an empty working directory, and a parent-death signal so nothing outlives the job.
use crate::config::home;
use anyhow::{Context, Result, bail};
use asscode_sandbox::spawn::spawn;
use std::{
    env,
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH").map(|path| env::split_paths(&path).collect()).unwrap_or_default();
    if let Some(home) = home() {
        dirs.push(home.join(".local/bin"));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    dirs.retain(|dir| dir.is_absolute());
    dirs
}

pub fn find(name: &str) -> Option<PathBuf> {
    search_dirs().into_iter().map(|dir| dir.join(name)).find(|path| {
        path.metadata().is_ok_and(|meta| {
            meta.is_file() && std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
        })
    })
}

/// AssCode's own Codex home: its own login, sessions and profiles, and none of the global instruction files in the
/// user's ~/.codex (Codex always reads `$CODEX_HOME/AGENTS.md`; a separate home is the only way to leave it out).
pub fn codex_home() -> Option<PathBuf> {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home().map(|home| home.join(".local/share")))?;
    let dir = base.join("asscode/codex");
    if !dir.is_dir() {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).ok()?;
    }
    Some(dir)
}

fn command(exe: &Path, args: &[&str], workdir: Option<&Path>) -> Command {
    let mut command = Command::new(exe);
    command.args(args).env_clear();
    if exe.file_name().is_some_and(|name| name == "codex")
        && let Some(home) = codex_home()
    {
        command.env("CODEX_HOME", home);
    }
    let path = env::join_paths(search_dirs()).unwrap_or_default();
    command.env("PATH", path);
    for key in
        ["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "LANG"]
    {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    if let Some(dir) = workdir {
        command.current_dir(dir);
    }
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

fn wait_for(child: &mut Child, limit: Duration) -> Result<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("timed out after {} s", limit.as_secs());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Short status queries (`auth status`, `login status`). Output is capped.
pub fn run_captured(exe: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let mut child = spawn(command(exe, args, None).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()))
        .with_context(|| format!("cannot run {}", exe.display()))?;
    let mut out = child.stdout.take().context("no output")?;
    let mut err = child.stderr.take().context("no output")?;
    let reader = thread::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut out).take(64 * 1024).read_to_end(&mut text);
        let _ = (&mut err).take(64 * 1024).read_to_end(&mut text);
        text
    });
    wait_for(&mut child, limit).with_context(|| format!("{} {}", exe.display(), args.join(" ")))?;
    Ok(String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned())
}

/// A provider run: the prompt goes in on stdin, events come out on stdout, stderr is discarded.
/// The desktop session's variables a sign-in needs to open the browser.
fn with_display(command: &mut Command) -> &mut Command {
    for key in
        ["WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP", "BROWSER"]
    {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

/// A sign-in that may ask for a code on its standard input (piped); output piped; no time limit.
pub fn spawn_login_with_input(exe: &Path, args: &[&str]) -> Result<Child> {
    spawn(
        with_display(&mut command(exe, args, None)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()),
    )
    .with_context(|| format!("cannot start {}", exe.display()))
}

/// `codex login` with its output piped (it prints the sign-in link) and no time limit; the caller waits.
pub fn spawn_login(exe: &Path) -> Result<Child> {
    spawn(
        with_display(&mut command(exe, &["login"], None))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .with_context(|| format!("cannot start {}", exe.display()))
}

pub fn spawn_streaming(exe: &Path, args: &[&str], workdir: &Path, prompt: &str) -> Result<Child> {
    spawn_streaming_with(exe, args, workdir, prompt, &[])
}

/// Like `spawn_streaming`, with variables for this one process only (the owner's MCP header values for Codex).
pub fn spawn_streaming_with(
    exe: &Path,
    args: &[&str],
    workdir: &Path,
    prompt: &str,
    vars: &[(String, String)],
) -> Result<Child> {
    let mut child = spawn(
        command(exe, args, Some(workdir))
            .envs(vars.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .with_context(|| format!("cannot start {}", exe.display()))?;
    let mut stdin = child.stdin.take().context("no stdin")?;
    let prompt = prompt.to_owned();
    thread::spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    });
    Ok(child)
}

pub fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub fn finish(mut child: Child, name: &str) -> Result<()> {
    let status = child.wait()?;
    if !status.success() {
        bail!("{name} exited with {status}");
    }
    Ok(())
}

pub fn run_guard(guard: &Path, model: &str, prompt: &Path, schema: &Path, out: &Path, allow_cpu: bool) -> Result<i32> {
    let (prompt, schema, out) = (prompt.to_string_lossy(), schema.to_string_lossy(), out.to_string_lossy());
    let mut args = vec![
        "run",
        "--model",
        model,
        "--category",
        "asscode",
        "--agent",
        "asscode",
        "--wait",
        "600",
        "--prompt-file",
        &prompt,
        "--schema",
        &schema,
        "--out",
        &out,
    ];
    if allow_cpu {
        args.push("--allow-cpu");
    }
    let mut child = spawn(command(guard, &args, None).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()))
        .context("cannot start the local model guard")?;
    let status = wait_for(&mut child, Duration::from_secs(1800))?;
    Ok(status.code().unwrap_or(-1))
}
