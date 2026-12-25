//! Linux refuses to start a program when one of its arguments or environment variables is too long, and only says
//! "Argument list too long (os error 7)". Say which one it is, and how long, before trying.
use std::{
    ffi::OsStr,
    fmt, io,
    process::{Child, Command},
};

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
