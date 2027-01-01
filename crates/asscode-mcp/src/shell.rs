//! The command tools: bash in the sandbox or, when the owner allows it, on the desktop; background jobs; registered
//! commands.
use super::*;

/// How long a bash call waits for the owner to answer "turn network on?".
pub(crate) const NETWORK_QUESTION_WAIT: Duration = Duration::from_secs(90);

/// Said with every result of a command that ran on the owner's desktop.
pub(crate) const DESKTOP_NOTE: &str = "Desktop commands run outside the sandbox. Changes are immediate, not tracked, and cannot \
                            be undone by AssCode.";

/// Said with the result of a desktop command that starts a build (28 Dec 2026: a kernel was built twice on the
/// drive through desktop commands, against the owner's rule, and the rule was read only afterwards).
const BUILD_ON_DESKTOP: &str = "[AssCode] This desktop command looks like a build. The owner's rule: builds run in the \
                                RAM sandbox (bash with ram_scope: \"build\"; output in /ram, copied out from the folder \
                                $ASSCODE_RAM_HOST names), not through desktop commands and not on the drive. If this \
                                one cannot run in the sandbox, say why in your report. Otherwise stop it by its exact \
                                process IDs and run it there.\n";

/// A command line that starts a compiler-heavy build: make, ninja, makepkg, cargo, cmake --build, meson compile, or
/// a script named build*.sh. Text in single quotes is not looked at (a grep for "make -j" is not a build).
fn looks_like_build(command: &str) -> bool {
    static BUILD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"(?x)
            (?: ^ | [;&|(\n"] | \b(?:time|nice|exec|env|then|do|sudo|pkexec)\s ) \s*
            (?: makepkg\b | ninja\b | make\s+-j | make\s*(?:$|[;&|)"\n])
              | cargo\s+(?:build|test|check|clippy|install|run)\b
              | cmake\s+--build\b | meson\s+compile\b )
            | (?: \b(?:bash|sh|source|exec)\s+(?:-[a-mo-zA-Z]\S*\s+)* | (?:^|[;&|("\n])\s*(?:\w+=\S*\s+)* \.?/? ) [\w./$\{}-]* \bbuild[\w-]*\.sh\b
            "#,
        )
        .expect("build pattern")
    });
    let mut quoted = false;
    let seen: String = command
        .chars()
        .filter(|c| {
            if *c == '\'' {
                quoted = !quoted;
                false
            } else {
                !quoted
            }
        })
        .collect();
    BUILD.is_match(&seen)
}

#[test]
fn a_build_on_the_desktop_is_recognised_and_looking_at_one_is_not() {
    for build in [
        // The command of 28 Dec, shortened.
        r#"R=/mnt/x/runs/frl; mkdir -p $R/work; setsid -f bash -c "cd $D && LV=-stock-144 WORK=$R/work JOBS=6 bash ./build.sh > $R/logs/build.log 2>&1""#,
        "cd linux && make -j6 bzImage",
        "cd pkg && makepkg -s --noconfirm",
        "cargo build --release",
        "cd ~/proj && time cargo test",
        "bash scripts/build-package.sh mesmerize-settings",
        "cmake --build out",
        "cd x; make",
        "./build.sh",
        "$D/build-all.sh",
    ] {
        assert!(looks_like_build(build), "{build}");
    }
    for other in [
        "ls -la; git status --short",
        "tail -3 $R/logs/build.log",
        "ps -eo pid,args | grep -E 'build.sh|make -j' | grep -v grep",
        "echo make sure it is there; pacman -Q asscode",
        "bash -n $D/build.sh && echo syntax ok",
        "cat scripts/build-package.sh",
        "sed -n 1,20p Makefile",
    ] {
        assert!(!looks_like_build(other), "{other}");
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CommandArgs {
    #[schemars(description = "Name of a registered command from list_commands")]
    pub name: String,
    #[schemars(description = "Approval request number, for a command that needed the owner's approval")]
    pub approval_id: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct BashArgs {
    #[schemars(description = "The bash command line to run in the workspace (as with bash -c)")]
    pub command: String,
    #[schemars(
        description = "Time limit in seconds (default 120, at most 1800; in the background default 3600, at most 21600, or 86400 on the desktop)"
    )]
    pub timeout_secs: Option<u64>,
    #[schemars(
        description = "Run it as a background job (renders, bakes, builds, long tests): returns a job id at once; check it with bash_job"
    )]
    #[serde(default)]
    pub background: bool,
    #[schemars(
        description = "Run on the owner's real desktop for host-only work such as starting Unreal through the one-editor guard. Requires Settings → Commands on my desktop. When off, the command is refused immediately; do not ask again. Changes are immediate and outside Undo. Use the sandbox for everything else."
    )]
    #[serde(default)]
    pub desktop: bool,
    #[schemars(
        with = "Option<String>",
        description = "Optional RAM sandbox: build (every processor thread except those of two cores kept free for the owner, $ASSCODE_JOBS says how many; 32 GiB memory cap, 24 GiB private /tmp), small (light checks only: 2 threads, 4 GiB memory including its 2 GiB /tmp; a command that needs more is ended and the result says so) or vm (like build with every thread, plus owner-enabled /dev/kvm; give guests -smp $ASSCODE_JOBS). Each runs in a user systemd scope; Cargo builds there go to RAM (CARGO_TARGET_DIR is /tmp/asscode/cargo-target, gone when the call ends). Use build for tools/ram bash lab/mm-harnesses. Never combine with desktop."
    )]
    pub ram_scope: Option<RamScope>,
    #[schemars(
        description = "Give the sandbox a network of its own with only loopback (127.0.0.1): programs in it may listen and connect to each other (test servers, nested compositors), and nothing reaches the machine's network or the internet. Use it for tests that open sockets. Not with desktop."
    )]
    #[serde(default)]
    pub private_net: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct JobArgs {
    #[schemars(description = "The background job's id; omit for action list")]
    #[serde(default)]
    pub id: String,
    #[schemars(description = "\"status\" (default), \"list\" or \"stop\"")]
    #[serde(default)]
    pub action: Option<String>,
    #[schemars(description = "Wait up to this many seconds for the job to finish before answering (at most 600)")]
    #[serde(default)]
    pub wait_secs: Option<u64>,
    #[schemars(
        description = "For action list: also show the older finished jobs (default false: running jobs and the 10 newest others)"
    )]
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NoArgs {}

/// Network failures as common tools report them.
fn needs_network(stdout: &str, stderr: &str) -> bool {
    let text = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    [
        "could not resolve host",
        "temporary failure in name resolution",
        "name or service not known",
        "network is unreachable",
        "failed to connect",
        "connection refused",
        "could not connect",
        "unable to access",
        "getaddrinfo",
        "no route to host",
        "failed to lookup address",
        "dns error",
        "network unreachable",
        "operation not permitted (os error 1)",
        "socket: operation not permitted",
        "failed to download",
        "error sending request",
        "network error",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

impl AssCodeTools {
    /// Ordinary Bash uses the overlay. Only an explicit desktop request with owner permission can skip it.
    pub(crate) fn run_bash(&self, args: &BashArgs, audit: &mut Value) -> std::result::Result<(String, bool), String> {
        if args.command.trim().is_empty() || args.command.len() > 64 * 1024 || args.command.contains('\0') {
            return Err("give a command line of at most 64 KiB".into());
        }
        if args.background && !self.offered().iter().any(|tool| tool == "bash_job") {
            return Err("background work needs bash_job for status and cancellation; it is not offered here".into());
        }
        if args.desktop && args.ram_scope.is_some() {
            return Err("ram_scope is a sandbox option; omit desktop to use it".into());
        }
        if args.desktop && args.private_net {
            return Err("private_net is a sandbox option; omit desktop to use it".into());
        }
        if self.state.local && (args.desktop || args.background || args.ram_scope.is_some()) {
            return Err("Local tools only allow foreground sandbox commands".into());
        }
        if args.desktop && !asscode_store::settings::load(&self.state.store).desktop {
            return Err("DESKTOP COMMANDS ARE OFF in Settings → Commands on my desktop. Nothing ran. \
                        Use the sandbox for supported work; do not prompt or retry desktop commands while off."
                .into());
        }
        // What the owner is shown and asked about is the command as the model wrote it, never the line added below.
        let written = args.command.clone();
        // The command learns its action id (the same when it is repeated after a cut): see `journal`.
        let call =
            self.state.calls.lock().ok().and_then(|calls| calls.iter().find(|call| call.0 == args.command).cloned());
        let with_id;
        let args = match &call {
            Some((_, action, _)) => {
                with_id = BashArgs {
                    command: format!("export {}={action}\n{}", journal::ACTION_ENV, args.command),
                    background: args.background,
                    desktop: args.desktop,
                    ram_scope: args.ram_scope,
                    timeout_secs: args.timeout_secs,
                    private_net: args.private_net,
                };
                &with_id
            }
            None => args,
        };
        // A build on the desktop is named at once, in the result the model reads next (not left to the rules alone).
        let named =
            |text: String| if args.desktop && looks_like_build(&args.command) { text + BUILD_ON_DESKTOP } else { text };
        if args.background {
            return self.start_background(args, audit).map(|text| (named(text), true));
        }
        let timeout = Duration::from_secs(args.timeout_secs.unwrap_or(120).clamp(1, 1800));
        if args.desktop {
            return self.run_on_desktop(&args.command, timeout).map(|(text, ok)| (named(text), ok));
        }
        let job = self.state.undo.parent().ok_or("no job folder")?.to_path_buf();
        // One command at a time on this turn's overlay: two at the same moment made one of them fail with "bwrap:
        // Can't make overlay mount ... busy". The second one waits for the first (run and copy-back).
        let (_one_at_a_time, waited) = take_turn(&job.join("sandbox.lock"))
            .map_err(|error| format!("could not take this turn's sandbox: {error}"))?;
        let mut plan = self.sandbox_plan(&job, args.ram_scope)?;
        plan.loopback = args.private_net;
        let started = SystemTime::now();
        let output = plan
            .run(&args.command, timeout, None)
            .map_err(|error| format!("the sandbox refused to run it: {error}"))?;
        let code = if output.timed_out { 124 } else { output.code.unwrap_or_else(|| 128 + output.signal.unwrap_or(1)) };
        let success = !output.timed_out && output.code == Some(0);
        let mut text = format!(
            "exit status {code}{}\n--- stdout ---\n{}\n--- stderr ---\n{}{}\n",
            if output.timed_out { " (timed out)" } else { "" },
            output.stdout,
            output.stderr,
            if output.output_truncated { "\n[output truncated]" } else { "" }
        );
        if !output.note.is_empty() {
            text.push_str(&format!("{}\n", output.note));
        }
        let (report, unchanged) = {
            let _guard = self.edit_lock().map_err(|error| error.to_string())?;
            if let Some((_, _, id)) = &call {
                journal::applying(self.run_dir(), id);
            }
            self.apply_plan(&plan, started)
        };
        audit["workspace_unchanged"] = json!(unchanged);
        text.push_str(&report);
        if let Some(waited) = waited {
            text.push_str(&waited);
        }
        if !self.state.local
            && !plan.network
            && !plan.loopback
            && !success
            && needs_network(&output.stdout, &output.stderr)
        {
            // Ask the owner (the desktop shows the question) and wait a little for the answer.
            let store = &self.state.store;
            let answer = asscode_store::settings::request(store, "network", &written).ok().map(|id| {
                let asked = std::time::Instant::now();
                while asked.elapsed() < NETWORK_QUESTION_WAIT && asscode_store::settings::is_pending(store, &id) {
                    std::thread::sleep(Duration::from_millis(300));
                }
                asscode_store::settings::load(store).network
            });
            text.push_str(match answer {
                Some(true) => {
                    "NETWORK WAS OFF: this command seems to need network access. The owner has now switched network \
                     on: run the command again.\n"
                }
                _ => {
                    "NETWORK IS OFF: this command seems to need network access, which the owner has switched off in \
                     AssCode's settings. AssCode asked the owner whether to turn it on and it is still off. Do not work \
                     around it; report that this step needs network.\n"
                }
            });
        }
        Ok((text, success))
    }

    /// A command on the owner's desktop (the owner's setting was checked): the real folders, the real process table,
    /// the desktop session. Nothing is overlaid, so nothing comes back and nothing can be undone by AssCode.
    fn run_on_desktop(&self, command: &str, timeout: Duration) -> std::result::Result<(String, bool), String> {
        let output = asscode_sandbox::run_on_desktop(
            &asscode_sandbox::Desktop { cwd: self.workspace(), log: None },
            command,
            timeout,
        )
        .map_err(|error| format!("the command could not be started on the desktop: {error:#}"))?;
        let code = if output.timed_out { 124 } else { output.code.unwrap_or_else(|| 128 + output.signal.unwrap_or(1)) };
        let text = format!(
            "exit status {code}{}\n--- stdout ---\n{}\n--- stderr ---\n{}{}\n{DESKTOP_NOTE}\n",
            if output.timed_out { " (timed out)" } else { "" },
            output.stdout,
            output.stderr,
            if output.output_truncated { "\n[output truncated]" } else { "" }
        );
        Ok((text, !output.timed_out && output.code == Some(0)))
    }

    /// A detached runner (`asscode _bash-job DIR`) outlives the tool server. Only sandbox jobs use an overlay.
    fn start_background(&self, args: &BashArgs, audit: &mut Value) -> std::result::Result<String, String> {
        let store = &self.state.store;
        let jobs = background::jobs_dir(store);
        fs::create_dir_all(&jobs).map_err(|error| error.to_string())?;
        // A full house is a queue, not a refusal: the job waits its turn and starts by itself.
        let running = background::running(store);
        let ahead = background::queued(store).len();
        let wait_in_line = running.len() >= background::MAX_RUNNING || ahead > 0;
        if wait_in_line && ahead >= background::MAX_QUEUED {
            return Err(format!(
                "{} background jobs are running and {ahead} are waiting; wait for one or use bash_job action list",
                running.len()
            ));
        }
        let id = background::new_id();
        let dir = jobs.join(&id);
        let plan = if args.desktop {
            None
        } else {
            let mut plan = self.sandbox_plan(&dir, args.ram_scope)?;
            plan.loopback = args.private_net;
            Some(plan)
        };
        fs::create_dir_all(dir.join("log")).map_err(|error| error.to_string())?;
        if wait_in_line {
            fs::write(dir.join("queued"), []).map_err(|error| error.to_string())?;
        }
        let mut spec = background::Spec {
            id: id.clone(),
            command: args.command.clone(),
            timeout_secs: 0,
            started: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs()),
            // A command on the desktop needs no overlay: it works in the real folders.
            plan,
            desktop: args.desktop,
            cwd: self.workspace().to_path_buf(),
        };
        let timeout = args.timeout_secs.unwrap_or(3600).clamp(1, spec.limit());
        spec.timeout_secs = timeout;
        asscode_store::storage::write_atomic(
            &dir.join("spec.json"),
            &serde_json::to_vec_pretty(&spec).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let index = self.job_index();
        fs::create_dir_all(&index).map_err(|e| e.to_string())?;
        fs::write(dir.join("owner"), &self.state.scope).map_err(|e| e.to_string())?;
        let label: String = args
            .command
            .lines()
            .find(|line| !line.starts_with(&format!("export {}=", journal::ACTION_ENV)))
            .unwrap_or("")
            .chars()
            .take(96)
            .collect();
        let label = match (args.desktop, args.ram_scope) {
            (true, _) => format!("[desktop] {label}"),
            (_, Some(scope)) => format!("[RAM: {}] {label}", scope.name()),
            _ => label,
        };
        fs::write(index.join(&id), label).map_err(|e| e.to_string())?;
        background::launch(&dir).map_err(|error| format!("could not start the background job: {error}"))?;
        audit["job_id"] = json!(id);
        if args.desktop {
            return Ok(format!(
                "started background job {id} on the owner's desktop (time limit {timeout} s). The job can run between \
                 turns. Check output and the final result with bash_job (id {id}); action stop requests termination of \
                 its process group. {DESKTOP_NOTE}"
            ));
        }
        Ok(format!(
            "started background job {id} (time limit {} min). It keeps running after this turn. Check it with bash_job \
             (id {id}): it shows the latest output while it runs, and once it has finished the first check applies its \
             file changes (each can be undone).",
            timeout / 60
        ))
    }
}

#[tool_router(router = shell_tools, vis = "pub(crate)")]
impl AssCodeTools {
    #[tool(
        description = "Run any bash command line (pipes, scripts, builds, tests, git, sed...) in AssCode's sandbox: an overlay of the workspace without protected paths, no home folder, read-only system, its own process space, network only if the owner switched it on. Afterwards every file it created, changed or deleted in the workspace is applied back through the same checks as write_file (protected paths refused; new symbolic links not put into the real folders; files changed meanwhile left alone; git-ignored build output not copied back, but ignored pages, pictures, logs and scripts are), and each applied change can be undone by the owner. Returns the real exit status, output and the list of applied changes. With desktop: true the command runs on the owner's real desktop instead (see that parameter): use it only for what the sandbox cannot do, such as starting the Unreal editor through its guard. Every command gets $ASSCODE_ACTION_ID, an id that stays the same when the command is repeated after an interruption: send it as the idempotency key with any request that changes something at an outside service."
    )]
    pub(crate) fn bash(&self, Parameters(args): Parameters<BashArgs>) -> Result<CallToolResult, McpError> {
        let mut log = json!({"command": args.command.chars().take(500).collect::<String>(),
            "command_truncated": args.command.chars().nth(500).is_some(), "timeout_secs": args.timeout_secs});
        if args.desktop {
            log["desktop"] = json!(true);
        }
        if let Some(scope) = args.ram_scope {
            log["ram_scope"] = json!(scope);
        }
        let outcome = self.run_bash(&args, &mut log);
        match outcome {
            Ok((mut text, success)) => {
                if !success && !args.desktop {
                    text.push_str(&updates::sandbox_note(&args.command, &text));
                }
                if !success && !args.desktop && text.contains("No such file") {
                    // A file a desktop command wrote under /tmp is not in the sandbox, whose /tmp is its own. Until
                    // 1.0.50 the model saw only "No such file" and had to work that out (owner, 31 Dec 2026).
                    text.push_str(&updates::desktop_tmp_note(&args.command, |path| path.exists()));
                }
                let first = text.lines().next().unwrap_or_default().to_owned();
                self.record("bash", log, if success { "ok" } else { "failed" }, &first);
                if success { ok(text) } else { Ok(CallToolResult::error(vec![ContentBlock::text(text)])) }
            }
            Err(reason) => {
                self.record("bash", log, "refused", &reason);
                refused(reason)
            }
        }
    }

    #[tool(
        description = "Use action list without id to discover this chat/task's jobs: those running and the 10 newest others (all: true for every one). With id, status waits up to wait_secs (max 600) and collects the result. Only sandboxed jobs apply changes on first collection. Desktop changes are immediate. action stop requests cancellation; check status for the final result."
    )]
    pub(crate) fn bash_job(&self, Parameters(args): Parameters<JobArgs>) -> Result<CallToolResult, McpError> {
        let mut log = json!({"id": args.id, "action": args.action, "wait_secs": args.wait_secs});
        if args.action.as_deref() == Some("list") {
            let jobs = self.jobs(false);
            let result = if jobs.is_empty() {
                "No background jobs for this chat or task.".into()
            } else if args.all {
                jobs.join("\n")
            } else {
                updates::short_list(jobs, 10)
            };
            return self.finish("bash_job", log, Ok(result));
        }
        let result = (|| -> std::result::Result<String, String> {
            if !background::valid_id(&args.id) {
                return Err("no such background job".into());
            }
            let dir = background::jobs_dir(&self.state.store).join(&args.id);
            if dir.join("owner").exists()
                && fs::read_to_string(dir.join("owner")).ok().as_ref() != Some(&self.state.scope)
            {
                return Err("no such background job for this chat or task".into());
            }
            let spec: background::Spec = serde_json::from_slice(
                &fs::read(dir.join("spec.json")).map_err(|_| "no such background job".to_string())?,
            )
            .map_err(|error| error.to_string())?;
            if spec.plan.is_some() == spec.desktop {
                return Err("job mode and sandbox plan disagree".into());
            }
            let context = if spec.desktop {
                log["desktop"] = json!(true);
                " on the desktop"
            } else if let Some(scope) = spec.plan.as_ref().and_then(|plan| plan.ram_scope) {
                log["ram_scope"] = json!(scope);
                if scope == RamScope::Vm { " in the KVM sandbox" } else { " in the RAM sandbox" }
            } else {
                ""
            };
            let now = || SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
            if args.action.as_deref() == Some("stop") {
                let requested = background::stop(&dir, spec.desktop);
                log["stop_requested"] = json!(requested);
                if dir.join("applied.txt").exists() {
                    log["repeat"] = json!(true);
                }
                return Ok(if requested {
                    if spec.desktop {
                        format!(
                            "requested stop for desktop job {} and its process group; check status for the result",
                            args.id
                        )
                    } else {
                        format!(
                            "stopping background job {} (its changes so far come back with the next check)",
                            args.id
                        )
                    }
                } else {
                    format!("no stop request sent for background job {}{context}; check its status", args.id)
                });
            }
            if let Some(action) = args.action.as_deref().filter(|action| *action != "status") {
                return Err(format!("unknown action {action:?} (use list, status or stop)"));
            }
            let wait = Duration::from_secs(args.wait_secs.unwrap_or(0).min(600));
            let asked = std::time::Instant::now();
            while !dir.join("done.json").exists() && background::runner(&dir).is_some() && asked.elapsed() < wait {
                std::thread::sleep(Duration::from_millis(500));
            }
            let done: Option<background::Done> =
                fs::read(dir.join("done.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let Some(done) = done else {
                if background::runner(&dir).is_none() {
                    return Err(format!("background job {}{context} ended without recording a result", args.id));
                }
                if dir.join("queued").exists() {
                    let ahead = background::queued(&self.state.store).iter().take_while(|id| **id != args.id).count();
                    return Ok(format!(
                        "background job {}{context} is waiting for a free slot ({} of {} slots busy on this machine, \
                         {ahead} job(s) ahead of it). It starts by itself; its time limit counts from then.",
                        args.id,
                        background::running(&self.state.store).len(),
                        background::MAX_RUNNING
                    ));
                }
                let tail = background::output_tail(&dir, 6000);
                let elapsed = now().saturating_sub(spec.started);
                return Ok(format!(
                    "background job {}{context} is still running ({} min {} s so far, limit {} s)\n--- latest output ---\n{}",
                    args.id,
                    elapsed / 60,
                    elapsed % 60,
                    spec.timeout_secs,
                    tail
                ));
            };
            let elapsed = done.ended.saturating_sub(spec.started);
            let code =
                if done.timed_out { Some(124) } else { done.code.or_else(|| done.signal.map(|signal| 128 + signal)) };
            let status = code.map_or_else(|| "no exit status".into(), |code| format!("exit status {code}"));
            let mut text = format!(
                "background job {}{context} finished: {status}{} after {} min {} s\n",
                args.id,
                if done.timed_out {
                    " (timed out)"
                } else if done.stopped {
                    " (stopped)"
                } else {
                    ""
                },
                elapsed / 60,
                elapsed % 60
            );
            if !done.error.is_empty() {
                text.push_str(&format!(
                    "{}: {}\n",
                    if spec.desktop { "it could not be run on the desktop" } else { "the sandbox refused to run it" },
                    done.error
                ));
            }
            if !done.note.is_empty() {
                text.push_str(&format!("{}\n", done.note));
            }
            text.push_str(&format!("--- output (end) ---\n{}\n", background::output_tail(&dir, 12000)));
            // The first check after it ended applies its changes; later checks repeat that report.
            let applied = dir.join("applied.txt");
            // Two parallel status calls must not both collect the same overlay.
            let guard = File::open(&dir).map_err(|e| e.to_string())?;
            guard.lock().map_err(|e| e.to_string())?;
            log["exit_code"] = json!(code);
            let succeeded = done.code == Some(0)
                && done.signal.is_none()
                && !done.timed_out
                && !done.stopped
                && done.error.is_empty();
            log["succeeded"] = json!(succeeded);
            let report = match (fs::read_to_string(&applied), &spec.plan) {
                (Ok(report), Some(_)) => {
                    log["repeat"] = json!(true);
                    format!("{report}(already applied at an earlier check)\n")
                }
                // A command on the desktop worked in the real folders: nothing waits to be brought back.
                (repeat, None) => {
                    if repeat.is_ok() {
                        log["repeat"] = json!(true);
                    } else {
                        fs::write(&applied, "").map_err(|error| error.to_string())?;
                    }
                    format!("{DESKTOP_NOTE}\n")
                }
                (Err(_), Some(plan)) => {
                    let _edits = self.edit_lock().map_err(|error| error.to_string())?;
                    let started = UNIX_EPOCH + Duration::from_secs(spec.started);
                    let (report, unchanged) = self.apply_plan(plan, started);
                    log["workspace_unchanged"] = json!(unchanged);
                    fs::write(&applied, &report).map_err(|error| error.to_string())?;
                    // The job's overlays (work/work has no permissions; remove_overlay opens it up first).
                    remove_overlay(&dir);
                    report
                }
            };
            text.push_str(&report);
            Ok(text)
        })();
        // The audit keeps the first line (running / finished with its exit status), like bash.
        match result {
            Ok(text) => {
                // A status query that collected a failed command must agree with the audit and foreground Bash.
                let failed = log["succeeded"] == false;
                let verdict = if failed { "failed" } else { "ok" };
                self.record("bash_job", log, verdict, text.lines().next().unwrap_or_default());
                if failed { Ok(CallToolResult::error(vec![ContentBlock::text(text)])) } else { ok(text) }
            }
            Err(reason) => {
                self.record("bash_job", log, "refused", &reason);
                refused(reason)
            }
        }
    }

    #[tool(
        description = "List the commands the operator registered for this workspace, and whether each needs the owner's approval."
    )]
    pub(crate) fn list_commands(&self, Parameters(_): Parameters<NoArgs>) -> Result<CallToolResult, McpError> {
        let lines: Vec<String> = self
            .state
            .profile
            .commands
            .iter()
            .map(|(name, command)| {
                let approval = if command.requires_approval() { "needs approval" } else { "routine" };
                format!("{name}: {} {} ({approval})", command.program.display(), command.args.join(" "))
            })
            .collect();
        self.record("list_commands", json!({}), "ok", &format!("{} commands", lines.len()));
        ok(if lines.is_empty() { "No commands are registered.".into() } else { lines.join("\n") })
    }

    #[tool(
        description = "Run a registered command by name in AssCode's sandbox (no network, read-only workspace snapshot). Commands that need approval return a request number; call again with approval_id once the owner allows it."
    )]
    pub(crate) fn run_command(&self, Parameters(args): Parameters<CommandArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"name": args.name, "approval_id": args.approval_id});
        let profile = &self.state.profile;
        let command = match profile.command(&args.name) {
            Ok(command) => command,
            Err(error) => {
                self.record("run_command", log, "refused", &error.to_string());
                return refused(format!("{error}. Use list_commands to see the registered names."));
            }
        };
        if command.requires_approval() {
            let mut approvals = match asscode_store::approvals::Approvals::open(&self.state.store, true) {
                Ok(approvals) => approvals,
                Err(error) => return refused(format!("approvals are unavailable: {error}")),
            };
            match args.approval_id {
                None => {
                    let exact = json!({"program": command.program, "args": command.args}).to_string();
                    return match approvals.add(&self.state.fingerprint, &args.name, &exact) {
                        Ok(id) => {
                            self.record("run_command", log, "pending", &format!("approval request #{id}"));
                            ok(format!(
                                "This command needs the owner's approval. Request #{id} is waiting on the Approvals page. \
                                 Do not claim it ran. Once the owner allows it, call run_command again with approval_id={id}."
                            ))
                        }
                        Err(error) => refused(format!("could not request approval: {error}")),
                    };
                }
                Some(id) => {
                    if let Err(error) = approvals.consume(id, &self.state.fingerprint, &args.name) {
                        self.record("run_command", log, "refused", &error.to_string());
                        return refused(format!("not approved: {error}"));
                    }
                }
            }
        }
        let output = asscode_sandbox::run(&asscode_sandbox::Request {
            workspace: &profile.workspace,
            inputs: &command.inputs,
            program: &command.program,
            args: &command.args,
            timeout: Duration::from_millis(command.timeout_ms),
        });
        match output {
            Ok(output) => {
                let code = if output.timed_out {
                    124
                } else {
                    output.code.unwrap_or_else(|| 128 + output.signal.unwrap_or(1))
                };
                let text = format!(
                    "exit status {code}{}\n--- stdout ---\n{}\n--- stderr ---\n{}{}",
                    if output.timed_out { " (timed out)" } else { "" },
                    output.stdout,
                    output.stderr,
                    if output.output_truncated { "\n[output truncated]" } else { "" }
                );
                self.record(
                    "run_command",
                    log,
                    if output.success() { "ok" } else { "failed" },
                    &format!("exit {code}"),
                );
                if output.success() { ok(text) } else { Ok(CallToolResult::error(vec![ContentBlock::text(text)])) }
            }
            Err(error) => {
                self.record("run_command", log, "refused", &error.to_string());
                refused(format!("the sandbox refused to run it: {error}"))
            }
        }
    }
}
