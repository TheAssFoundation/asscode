//! Linux refuses to start a program when one of its arguments or environment variables is too long, and only says
//! "Argument list too long (os error 7)". Say which one it is, and how long, before trying.
use std::{
    ffi::OsStr,
    fmt, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Child, Command},
};

/// This program's file, to start it again. After an update Linux reports the replaced file as "/usr/bin/asscode
/// (deleted)", which cannot be started: then it is the updated program at the same path.
pub fn this_program() -> io::Result<PathBuf> {
    std::env::current_exe().map(|exe| in_place(&exe))
}

fn in_place(exe: &Path) -> PathBuf {
    let updated = exe.as_os_str().as_bytes().strip_suffix(b" (deleted)");
    let updated = updated.map(|path| PathBuf::from(std::ffi::OsString::from_vec(path.to_vec())));
    updated.filter(|path| !exe.exists() && path.is_file()).unwrap_or_else(|| exe.to_path_buf())
}

/// The most one argument or one `NAME=value` may take, with its closing NUL (MAX_ARG_STRLEN: 32 pages of 4 KiB).
pub const ONE_LIMIT: usize = 131_072;

/// Never holds or prints the text itself: arguments can be private.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong {
    program: String,
    what: String,
    bytes: usize,
    limit: usize,
}

impl fmt::Display for TooLong {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "{} was not started: {} is {} bytes and Linux allows at most {}",
            self.program, self.what, self.bytes, self.limit
        )
    }
}

impl std::error::Error for TooLong {}

/// Measure what `command` would be started with.
pub fn check(command: &Command) -> Result<(), TooLong> {
    let program = command
        .get_program()
        .to_string_lossy()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect::<String>();
    let too_long = |what: String, bytes: usize, limit: usize| {
        if bytes > limit { Err(TooLong { program: program.clone(), what, bytes, limit }) } else { Ok(()) }
    };
    let mut total = command.get_program().len() + 1;
    let mut option: Option<&OsStr> = None;
    for (index, arg) in command.get_args().enumerate() {
        // "argument 7 (after --append-system-prompt)": the option before it says what it is.
        let after = option.map(|option| format!(" (after {})", option.to_string_lossy())).unwrap_or_default();
        too_long(format!("argument {}{after}", index + 1), arg.len() + 1, ONE_LIMIT)?;
        total += arg.len() + 1;
        option = Some(arg).filter(|arg| arg.len() <= 40 && arg.as_encoded_bytes().starts_with(b"-"));
    }
    for (name, value) in command.get_envs() {
        let Some(value) = value else { continue };
        let bytes = name.len() + value.len() + 2;
        too_long(format!("environment variable {}", name.to_string_lossy()), bytes, ONE_LIMIT)?;
        total += bytes;
    }
    // Everything together, too: a quarter of the stack limit, as the system reports it.
    let most = unsafe { libc::sysconf(libc::_SC_ARG_MAX) };
    if let Ok(most) = usize::try_from(most) {
        too_long("everything passed to it together".into(), total, most)?;
    }
    Ok(())
}

/// `Command::spawn`, refusing up front with a named error what the kernel would refuse without a name.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    check(command).map_err(|error| io::Error::new(io::ErrorKind::ArgumentListTooLong, error))?;
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy of `sleep` is replaced while it runs, as an update does.
    #[test]
    fn a_program_replaced_by_an_update_can_be_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program");
        std::fs::copy("/usr/bin/sleep", &program).unwrap();
        // Another test's child, forked while the copy was open for writing, can hold it for a moment ("Text file
        // busy"): the kernel's own race between fork and exec, not what this test is about.
        let mut running = (0..50)
            .find_map(|_| match Command::new(&program).arg("30").spawn() {
                Ok(child) => Some(child),
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                }
                Err(error) => panic!("{error}"),
            })
            .expect("the copy could be started");
        std::fs::copy("/usr/bin/true", dir.path().join("new")).unwrap();
        std::fs::rename(dir.path().join("new"), &program).unwrap();
        let reported = std::fs::read_link(format!("/proc/{}/exe", running.id())).unwrap();
        running.kill().unwrap();
        running.wait().unwrap();
        assert!(Command::new(&reported).status().is_err(), "{reported:?}");
        assert_eq!(in_place(&reported), program);
        assert!(Command::new(in_place(&reported)).status().unwrap().success());
        // Nothing at that path any more, or a file that really has that name: left as it is.
        assert_eq!(in_place(Path::new("/nowhere/x (deleted)")), Path::new("/nowhere/x (deleted)"));
        let odd = dir.path().join("program (deleted)");
        std::fs::write(&odd, "").unwrap();
        assert_eq!(in_place(&odd), odd);
    }

    #[test]
    fn an_oversized_argument_or_variable_is_named_and_nothing_starts() {
        let dir = std::env::temp_dir().join(format!("asscode-spawn-{}", std::process::id()));
        let mut command = Command::new("/usr/bin/touch");
        command.arg(&dir).arg("--reference").arg("s3cret".repeat(30_000));
        let error = spawn(&mut command).unwrap_err().to_string();
        assert_eq!(
            error,
            "touch was not started: argument 3 (after --reference) is 180001 bytes and Linux allows at most 131072"
        );
        assert!(!dir.exists());
        let mut command = Command::new("/usr/bin/true");
        command.env("NOTES", "x".repeat(ONE_LIMIT));
        let error = spawn(&mut command).unwrap_err().to_string();
        assert!(error.contains("environment variable NOTES is 131079 bytes"), "{error}");
    }

    #[test]
    fn the_limit_is_the_kernels_own() {
        let run = |bytes: usize| {
            let mut command = Command::new("/usr/bin/true");
            command.env_clear().arg("x".repeat(bytes));
            (check(&command).is_ok(), command.status().is_ok())
        };
        assert_eq!(run(ONE_LIMIT - 1), (true, true), "the longest argument Linux takes");
        assert_eq!(run(ONE_LIMIT), (false, false));
    }

    #[test]
    fn many_ordinary_arguments_are_counted_together() {
        let mut command = Command::new("/usr/bin/true");
        command.args(vec!["x".repeat(100_000); 100]);
        let error = check(&command).unwrap_err().to_string();
        assert!(error.contains("everything passed to it together"), "{error}");
    }
}
