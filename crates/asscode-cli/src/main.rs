use anyhow::{Context, Result, bail};
use asscode_core::{continuation, queue, supervisor};
use asscode_policy as policy;
use asscode_policy::profile::Profile;
use asscode_store::approvals::Approvals;
use asscode_store::{handoffs, sessions};
use serde_json::{Value, json};
mod progress;

use std::{
    env,
    io::{self, IsTerminal, Read},
    path::Path,
    thread,
    time::Duration,
};

fn main() {
    if let Err(error) = run() {
        eprintln!("{}", json!({"error": error.to_string()}));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [action] if action == "--version" => {
            json!({"name": "asscode", "version": env!("CARGO_PKG_VERSION")})
        }
        [action] if action == "--help" => {
            println!(
                "AssCode
  asscode sessions <capture|list|restore> STORE KEY_OR_CHECKPOINT
  asscode handoffs import STORE SOURCE_ROOT
  asscode handoffs list STORE
  asscode handoffs show STORE HANDOFF_KEY
  asscode queue add STORE                         # read task JSON from stdin
  asscode queue list STORE
  asscode queue events STORE [AFTER_SEQUENCE]
  asscode queue receipts STORE TASK
  asscode queue gameplay-evidence STORE TASK TRUSTED_REPORT
  asscode queue <cancel|resume|approve|revise|archive> STORE TASK REASON
  asscode serve STORE [SLOTS] [--fixtures]
  asscode stop STORE
  asscode providers                                # Claude, OpenAI and Ollama: login, models, admission
  asscode local-check MODEL:TAG [--test]   # metadata or one synthetic schema challenge
  asscode qualify [--tools-only] [--live-web] [--json|--rows]   # conformance suite: MCP tools and provider CLIs
  asscode journal RUN_FOLDER...                    # tool calls of cut-off runs: finished, in flight, landed or not
  asscode changes STORE TASK                       # the files a task's model changed, as diffs
  asscode evidence STORE TASK|CHAT                 # a self-contained HTML evidence page for a job or chat
  asscode evidence-tidy STORE [--trash]            # old evidence pages no chat can use; --trash moves them to the trash
  asscode build-tidy [--delete] FOLDER...          # old Rust build folders below FOLDER; --delete deletes them for good
  asscode context STORE                            # what each shared app's folder holds, and what is on
  asscode context STORE <on|off> SOURCE            # share an app's context with new sessions, or stop
  asscode context STORE search PHRASE              # search the shared apps' past sessions
  asscode undo STORE TASK                          # undo them (refuses if a file was edited since)
  asscode sandbox propose PROFILE STORE COMMAND
  asscode sandbox run PROFILE STORE COMMAND [APPROVAL_ID]
  asscode approvals list STORE
  asscode approvals decide STORE ID <allow|deny> REASON
  asscode policy validate-cases WORKSPACE         # read a trusted case contract from stdin"
            );
            return Ok(());
        }
        [action, directory, options @ ..] if action == "serve" => {
            let (slots, fixtures) = match options {
                [] => (2, false),
                [flag] if flag == "--fixtures" => (2, true),
                [slots] => (text(slots)?.parse()?, false),
                [slots, flag] if flag == "--fixtures" => (text(slots)?.parse()?, true),
                _ => bail!("usage: asscode serve STORE [SLOTS] [--fixtures]"),
            };
            return supervisor::serve(Path::new(directory), slots, fixtures);
        }
        [action, directory] if action == "stop" => {
            supervisor::request_stop(Path::new(directory))?;
            json!({"shutdown_requested": true})
        }
        [action, tag, options @ ..] if action == "local-check" => {
            let test = match options {
                [] => false,
                [flag] if flag == "--test" => true,
                _ => bail!("usage: asscode local-check MODEL:TAG [--test]"),
            };
            asscode_providers::local::diagnostic(text(tag)?, test)?
        }
        [action] if action == "providers" => {
            let config = asscode_providers::Config::load()?;
            let statuses = asscode_providers::detect(&config);
            let admission: Vec<_> = statuses
                .iter()
                .filter(|status| status.available && status.provider != "ollama")
                .map(|status| {
                    let provider = asscode_providers::Provider::parse(&status.provider).expect("known provider");
                    let verdict = asscode_providers::admission::admit(&config, provider, None);
                    json!({"provider": status.provider, "admitted": verdict.is_ok(),
                           "reason": verdict.err().map(|error| format!("{error:#}"))})
                })
                .collect();
            json!({"providers": statuses, "admission_mode": config.admission, "admission": admission})
        }
        [action, store, task] if action == "changes" => {
            let mut all = Vec::new();
            for attempt in asscode_mcp::changes::task_attempts(Path::new(store), text(task)?) {
                all.extend(asscode_mcp::changes::changes(&asscode_mcp::undo_dir(&attempt.join("tools.jsonl")))?);
            }
            json!(all)
        }
        [action, store, item] if action == "evidence" => {
            let item = text(item)?;
            let page = if item.starts_with("chat-") {
                asscode_core::evidence::chat_page(Path::new(store), item)?
            } else {
                asscode_core::evidence::task_page(Path::new(store), item)?
            };
            json!({"page": page})
        }
        // Saved evidence pages no chat can use any more. Without --trash it only lists them.
        [action, store, flag @ ..] if action == "evidence-tidy" && (flag.is_empty() || flag == ["--trash"]) => {
            let pages = asscode_core::chat::review::outdated(Path::new(store), None);
            let bytes: u64 = pages
                .iter()
                .filter_map(|page| std::fs::metadata(page.with_extension("html")).ok())
                .map(|file| file.len())
                .sum();
            let trashed = if flag.is_empty() { 0 } else { asscode_core::chat::review::trash(&pages) };
            json!({"outdated": pages.len(), "bytes": bytes, "trashed": trashed, "pages": pages})
        }
        // Build folders nobody used for two weeks (three days on a nearly full drive). Without --delete it only lists them.
        [action, rest @ ..] if action == "build-tidy" && !rest.is_empty() => {
            use asscode_core::build_tidy;
            let delete = rest[0] == "--delete";
            let roots: Vec<std::path::PathBuf> =
                rest[usize::from(delete)..].iter().map(std::path::PathBuf::from).collect();
            anyhow::ensure!(
                !roots.is_empty() && roots.iter().all(|root| root.is_absolute()),
                "usage: asscode build-tidy [--delete] FOLDER... (full paths)"
            );
            let home = std::path::PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
            let days = |path: &Path| build_tidy::room(path).map_or(14, |(free, total)| build_tidy::days(free, total));
            let found = build_tidy::scan(&roots, &home, std::time::SystemTime::now(), days);
            let (mut deleted, mut freed, mut failed) = (Vec::new(), 0, Vec::new());
            for old in found.iter().filter(|found| delete && found.kept.is_none()) {
                match std::fs::remove_dir_all(&old.path) {
                    Ok(()) => {
                        deleted.push(&old.path);
                        freed += old.bytes;
                    }
                    Err(error) => failed.push(format!("{}: {error}", old.path.display())),
                }
            }
            json!({"found": found, "deleted": deleted, "freed": freed, "failed": failed})
        }
        [action, store] if action == "context" => {
            let sources = asscode_context::sources(Path::new(store));
            json!(sources.iter().map(asscode_context::read::overview).collect::<Vec<_>>())
        }
        [action, store, verb, what] if action == "context" => {
            let (store, what) = (Path::new(store), text(what)?);
            match text(verb)? {
                "search" => json!(asscode_context::history::search(&asscode_context::enabled(store), what, None)?),
                verb @ ("on" | "off") => {
                    let mut source = asscode_context::sources(store)
                        .into_iter()
                        .find(|source| source.id == what)
                        .context("no such source; `asscode context STORE` lists them")?;
                    source.enabled = verb == "on";
                    asscode_context::save(store, &source)?;
                    json!(asscode_context::read::overview(&source))
                }
                _ => bail!("usage: asscode context STORE [on SOURCE | off SOURCE | search PHRASE]"),
            }
        }
        [action, store, task] if action == "undo" => {
            json!(asscode_core::isolation::undo_task(Path::new(store), text(task)?)?)
        }
        [action, server, pairs @ ..] if action == "_mcp-headers" => {
            // Claude's headersHelper (see asscode_providers::claude_mcp_config): print the owner's header values,
            // read from their own files now, as one JSON object.
            anyhow::ensure!(pairs.len() % 2 == 0, "usage: asscode _mcp-headers SERVER [HEADER FILE]...");
            let pairs = pairs
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[header, file]| Ok((text(header)?.to_owned(), std::path::PathBuf::from(file))))
                .collect::<Result<Vec<_>>>()?;
            println!("{}", asscode_providers::headers_json(text(server)?, &pairs)?);
            return Ok(());
        }
        [action, dirs @ ..] if action == "journal" && !dirs.is_empty() => {
            // What became of the tool calls of these runs (turn or attempt folders whose processes are gone).
            let runs: Vec<_> = dirs
                .iter()
                .map(|dir| {
                    let dir = Path::new(dir);
                    json!({"dir": dir, "calls": asscode_mcp::journal::recover(dir), "report": asscode_mcp::journal::report(dir)})
                })
                .collect();
            json!({"runs": runs})
        }
        [action, config] if action == "_mcp" => {
            return asscode_mcp::serve_stdio(Path::new(config));
        }
        [action, dir] if action == "_bash-job" => {
            return asscode_mcp::background::run_job(Path::new(dir));
        }
        [action, config] if action == "_mcp-candidate" => {
            return asscode_mcp::qualify::serve_candidate(Path::new(config));
        }
        [action, options @ ..] if action == "qualify" => {
            let usage =
                "usage: asscode qualify [--tools-only | --for claude|openai|ollama] [--live-web] [--json | --rows]";
            let (mut tools_only, mut json_out, mut rows, mut only) = (false, false, false, None);
            let mut live_web = false;
            let mut options = options.iter();
            while let Some(flag) = options.next() {
                match flag.to_str().unwrap_or_default() {
                    "--tools-only" => tools_only = true,
                    "--live-web" => live_web = true,
                    "--json" => json_out = true,
                    "--rows" => rows = true,
                    "--for" => {
                        only = Some(asscode_providers::Provider::parse(text(options.next().context(usage)?)?)?);
                    }
                    _ => bail!(usage),
                }
            }
            return qualify(tools_only, json_out, rows, only, live_web);
        }
        [action, attempt, step] if action == "_provider" => {
            std::process::exit(supervisor::provider_worker(Path::new(attempt), text(step)?));
        }
        [action, millis, status] if action == "_fixture" => {
            thread::sleep(Duration::from_millis(text(millis)?.parse()?));
            std::process::exit(text(status)?.parse()?);
        }
        [resource, operation, directory, argument] if resource == "sessions" => {
            session(text(operation)?, Path::new(directory), text(argument)?)?
        }
        [resource, operation, directory, tail @ ..] if resource == "queue" => {
            queue_command(text(operation)?, Path::new(directory), tail)?
        }
        [resource, operation, directory, tail @ ..] if resource == "handoffs" => {
            handoff_command(text(operation)?, Path::new(directory), tail)?
        }
        [resource, operation, manifest, phase] if resource == "policy" && operation == "write" => {
            policy::replace(Path::new(manifest), text(phase)?.parse()?, io::stdin().lock())?
        }
        [resource, operation, rule, root @ ..] if resource == "policy" && operation == "verify-evidence" => {
            anyhow::ensure!(root.len() <= 1, "expected at most one evidence directory");
            policy::verify(serde_json::from_str(text(rule)?)?, io::stdin().lock(), root.first().map(Path::new))?
        }
        [resource, operation] if resource == "policy" && operation == "lifecycle" => {
            serde_json::to_value(continuation::decide(io::stdin().lock())?)?
        }
        [resource, operation, workspace] if resource == "policy" && operation == "validate-cases" => {
            let report = asscode_core::validation::python_cases(Path::new(workspace), io::stdin().lock())?;
            return print_and_exit(&serde_json::to_value(&report)?, i32::from(report.exit_status));
        }
        [resource, operation, profile, store, name, approval @ ..] if resource == "sandbox" => {
            let (profile, fingerprint) = Profile::load(Path::new(profile))?;
            let name = text(name)?;
            let command = profile.command(name)?;
            let store = Path::new(store);
            match (text(operation)?, approval) {
                ("propose", []) => {
                    anyhow::ensure!(command.requires_approval(), "command does not require approval");
                    let exact = json!({"program": command.program, "args": command.args});
                    let id = Approvals::open(store, true)?.add(&fingerprint, name, &exact.to_string())?;
                    json!({"id": id, "name": name, "exact_command": exact, "state": "pending"})
                }
                ("run", []) if !command.requires_approval() => {
                    return sandbox(&profile, command);
                }
                ("run", [id]) if command.requires_approval() => {
                    Approvals::open(store, true)?.consume(text(id)?.parse()?, &fingerprint, name)?;
                    return sandbox(&profile, command);
                }
                _ => bail!("command not admitted; request a one-time approval if required"),
            }
        }
        [resource, operation, store] if resource == "approvals" && operation == "list" => {
            json!(Approvals::open(Path::new(store), false)?.list()?)
        }
        [resource, operation, store, id, decision, reason] if resource == "approvals" && operation == "decide" => {
            let allow = match text(decision)? {
                "allow" => true,
                "deny" => false,
                _ => bail!("invalid operator decision"),
            };
            let id = text(id)?.parse()?;
            Approvals::open(Path::new(store), true)?.decide(id, allow, text(reason)?)?;
            json!({"id": id, "allowed": allow})
        }
        _ => bail!("unknown command; see asscode --help"),
    };
    serde_json::to_writer(io::stdout().lock(), &result)?;
    println!();
    Ok(())
}

/// Run the MCP tool conformance suite against this binary, then (unless --tools-only) the provider CLI
/// built-in-tools check, and save the qualification record. Exit 1 if anything required failed.
/// Rows with progress bars on a terminal; JSON when asked for or when the output goes to a program.
/// `only`: just what this provider needs. The tools' own checks are skipped when this build has passed them.
fn qualify(
    tools_only: bool,
    json_out: bool,
    rows: bool,
    only: Option<asscode_providers::Provider>,
    live_web: bool,
) -> Result<()> {
    let terminal = io::stdout().is_terminal();
    let pretty = !json_out && (terminal || rows);
    progress::set_live(terminal);
    let exe = env::current_exe()?;
    let known = only.filter(|_| !live_web).and_then(|_| asscode_mcp::qualify::current_tools(&exe));
    let mut record = if let Some(record) = known {
        record
    } else if pretty {
        println!(
            "{}",
            progress::bold(&format!(
                "AssCode {} · checking this build's tools and your CLIs",
                env!("CARGO_PKG_VERSION")
            ))
        );
        // The bar's length comes from the last run; a first run assumes about a hundred checks.
        let expected = asscode_mcp::qualify::last_check_count().max(1);
        let expected = if expected == 1 { 100 } else { expected };
        let mut failures = 0;
        let mut on_check = |tool: &str, passed: bool, done: usize| {
            failures += usize::from(!passed);
            let failed = if failures > 0 { format!(" · {failures} failed") } else { String::new() };
            progress::draw(
                "AssCode tools",
                (done as f64 / expected as f64).min(0.99),
                &format!("{done} checks · {tool}{failed}"),
            );
        };
        let record = asscode_mcp::qualify::run_suite(&exe, Some(&mut on_check), live_web);
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                progress::finish("AssCode tools", false, &format!("{error:#}"));
                return Err(error);
            }
        };
        let total = record.protocol.cases.len() + record.tools.values().map(|r| r.cases.len()).sum::<usize>();
        let all = record.protocol.passed && record.tools.values().all(|r| r.passed);
        progress::finish("AssCode tools", all, &format!("{total} checks"));
        let protocol = &record.protocol;
        let row = |name: &str, report: &asscode_mcp::qualify::ToolReport| {
            let ok = report.cases.iter().filter(|case| case.passed).count();
            progress::finish(
                &format!("  {name}"),
                report.passed,
                &progress::dim(&format!("{ok}/{} checks", report.cases.len())),
            );
        };
        row("protocol", protocol);
        for (name, report) in &record.tools {
            row(name, report);
        }
        record
    } else {
        asscode_mcp::qualify::run_suite(&exe, None, live_web)?
    };
    let mut summary = json!({"binary": record.binary, "protocol": record.protocol.passed,
        "tools": record.tools.iter().map(|(name, report)| (name.clone(), json!(report.passed))).collect::<serde_json::Map<_, _>>()});
    summary["web_requested"] = json!(live_web);
    summary["ollama_model_checked"] = json!(false);
    asscode_mcp::qualify::save(&record)?;
    if !tools_only && !asscode_providers::Config::load()?.local_only {
        let config = asscode_providers::Config::load()?;
        let mut clis = serde_json::Map::new();
        for provider in [asscode_providers::Provider::Claude, asscode_providers::Provider::OpenAi] {
            if only.is_some_and(|only| only != provider) {
                continue;
            }
            // A provider's own temporary trouble (capacity, overload, rate limits) is not a verdict on the CLI:
            // try again a little later, up to twice, before recording anything.
            let transient = |report: &anyhow::Result<asscode_mcp::qualify::CliReport>| {
                let text = match report {
                    Ok(report) => report
                        .checks
                        .iter()
                        .filter(|check| !check.passed)
                        .map(|check| check.detail.to_ascii_lowercase())
                        .collect::<Vec<_>>()
                        .join(" "),
                    Err(error) => format!("{error:#}").to_ascii_lowercase(),
                };
                ["at capacity", "overloaded", "rate limit", "try again later", "temporarily unavailable", "529", "503"]
                    .iter()
                    .any(|marker| text.contains(marker))
                    // The model skipped writing its tool list (step 0 of the check prompt): not a verdict on the CLI.
                    || text.contains("listed []")
            };
            let row = cli_row(provider.id());
            let probe = || {
                let busy = pretty.then(|| progress::Busy::start(row, "one small request on your plan"));
                let report = asscode_providers::probe::builtin_tools(&config, provider, &exe);
                if let Some(busy) = busy {
                    busy.stop();
                }
                report
            };
            let mut report = probe();
            // With the owner waiting for an answer, once and soon.
            for wait in if only.is_some() { &[10][..] } else { &[30, 90][..] } {
                let wait = *wait;
                if !transient(&report) {
                    break;
                }
                if pretty {
                    progress::finish(
                        row,
                        false,
                        &format!("temporary trouble on {}'s side; trying again in {wait} s", provider.label()),
                    );
                } else {
                    eprintln!("{} had temporary trouble on its side; trying again in {wait} s", provider.label());
                }
                std::thread::sleep(std::time::Duration::from_secs(wait));
                report = probe();
            }
            if pretty {
                match &report {
                    Ok(report) => progress::finish(
                        row,
                        report.passed,
                        &if report.passed {
                            report.version.clone()
                        } else {
                            let failed: Vec<_> =
                                report.checks.iter().filter(|c| !c.passed).map(|c| c.name.as_str()).collect();
                            format!("{} · failed: {}", report.version, failed.join(", "))
                        },
                    ),
                    Err(error) if format!("{error:#}").contains("plan admission refused") => progress::skip(
                        row,
                        "not checked: no plan-limit reading (the Usage Meter is not querying plan limits; nothing was sent)",
                    ),
                    Err(error) if optional_miss(error) => progress::skip(row, &format!("skipped, optional: {error:#}")),
                    Err(error) => progress::finish(row, false, &format!("{error:#}")),
                }
            }
            let value = match &report {
                Ok(report) => {
                    json!({"version": report.version, "passed": report.passed, "tools_through_mcp": report.tools_through_mcp})
                }
                Err(error) => json!({"error": format!("{error:#}")}),
            };
            clis.insert(provider.id().into(), value);
            match report {
                Ok(mut report) => {
                    report.binary = record.binary.clone();
                    record.clis.insert(provider.id().into(), report);
                }
                // A check that could not run proves nothing: no earlier result stands in for it.
                Err(_) => {
                    record.clis.remove(provider.id());
                }
            }
        }
        asscode_mcp::qualify::save(&record)?;
        summary["clis"] = json!(clis);
    }
    let failed: Vec<_> = record
        .tools
        .iter()
        .flat_map(|(tool, report)| {
            report.cases.iter().filter(|case| !case.passed).map(move |case| format!("{tool}: {}", case.name))
        })
        .chain(record.protocol.cases.iter().filter(|case| !case.passed).map(|case| format!("protocol: {}", case.name)))
        .collect();
    summary["failed_cases"] = json!(failed);
    // Ollama has no CLI to check; when it is not usable, say how to get it going (it stays optional).
    let ollama = asscode_providers::Config::load()
        .map(|config| asscode_providers::detect_provider(&config, asscode_providers::Provider::Ollama))
        .ok();
    let ollama_hints = ollama.as_ref().map(asscode_providers::ollama_hints).unwrap_or_default();
    if let Some(status) = &ollama {
        summary["ollama"] =
            json!({"available": status.available, "models": status.models, "note": status.note, "hints": ollama_hints});
    }
    summary["record"] = json!(asscode_mcp::qualify::record_path());
    if pretty {
        // Every provider is optional: a CLI that is missing, signed out or failing is simply not used.
        let mut usable = Vec::new();
        let mut unused = Vec::new();
        for (id, cli) in summary["clis"].as_object().into_iter().flatten() {
            let name = cli_row(id);
            if cli["passed"] == true {
                usable.push(name.to_string());
            } else if let Some(error) = cli["error"].as_str() {
                let error = if error.contains("plan admission refused") {
                    "not checked: no plan-limit reading, so nothing was sent (start mesmer-meter.service)"
                } else {
                    error
                };
                unused.push(format!("{name}: {error}"));
            } else {
                unused.push(format!("{name}: did not pass its check, so it is not used until a version passes"));
            }
        }
        println!();
        if failed.is_empty() {
            let with = if usable.is_empty() {
                "with local models only; no cloud CLI passed here (why below)".to_string()
            } else {
                format!("with {}", usable.join(" and "))
            };
            println!(" {} AssCode is ready to use {with}.", progress::good("Qualified."));
            for line in &unused {
                println!("   {} {}", progress::dim("–"), progress::dim(line));
            }
        } else {
            println!(" {} These tools failed and stay off until they pass:", progress::bad("Not qualified."));
            let cases = record
                .tools
                .iter()
                .flat_map(|(tool, report)| report.cases.iter().map(move |case| (tool.as_str(), case)))
                .chain(record.protocol.cases.iter().map(|case| ("protocol", case)))
                .filter(|(_, case)| !case.passed);
            for (tool, case) in cases {
                println!("   {} {tool}: {}", progress::bad("✗"), case.name);
                let detail: String = case.detail.chars().take(400).collect();
                if !detail.trim().is_empty() {
                    println!("     {}", progress::dim(detail.trim()));
                }
            }
        }
        match &ollama {
            Some(status) if status.available => println!(
                "   {} {}",
                progress::dim("–"),
                progress::dim(&format!("Ollama: {} local model(s) ready", status.models.len()))
            ),
            _ => {
                for hint in &ollama_hints {
                    println!("   {} {}", progress::dim("–"), progress::dim(hint));
                }
            }
        }
        if let Some(path) = asscode_mcp::qualify::record_path() {
            println!(" {}", progress::dim(&format!("Record: {}", path.display())));
        }
        std::process::exit(if failed.is_empty() { 0 } else { 1 });
    }
    print_and_exit(&summary, if failed.is_empty() { 0 } else { 1 })
}

/// A CLI check that could not run because the CLI is not set up: an optional provider, not a failure.
/// The CLI by its product and the command it is run as.
fn cli_row(id: &str) -> &'static str {
    if id == "claude" { "Claude Code (claude)" } else { "Codex (codex)" }
}

fn optional_miss(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_lowercase();
    ["not installed", "not signed in", "not logged in", "log in", "login", "sign in"]
        .iter()
        .any(|marker| text.contains(marker))
}

fn sandbox(profile: &Profile, command: &policy::profile::ApprovedCommand) -> Result<()> {
    let output = asscode_sandbox::run(&asscode_sandbox::Request {
        workspace: &profile.workspace,
        inputs: &command.inputs,
        program: &command.program,
        args: &command.args,
        timeout: Duration::from_millis(command.timeout_ms),
    })?;
    let code = if output.timed_out { 124 } else { output.code.unwrap_or_else(|| 128 + output.signal.unwrap_or(1)) };
    print_and_exit(&json!({"success": output.success(), "process": output}), code)
}

fn print_and_exit(result: &Value, code: i32) -> Result<()> {
    use std::io::Write;
    let mut stream = io::stdout().lock();
    serde_json::to_writer(&mut stream, result)?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    std::process::exit(code);
}

fn handoff_command(operation: &str, directory: &Path, tail: &[std::ffi::OsString]) -> Result<Value> {
    use handoffs::Handoffs;
    match (operation, tail) {
        ("import", [root]) => Ok(json!({
            "imported": Handoffs::open(directory, true)?.import(Path::new(root))?,
        })),
        ("list", []) => Ok(json!(Handoffs::open(directory, false)?.list()?)),
        ("show", [key]) => {
            let key = text(key)?;
            let handoff = Handoffs::open(directory, false)?.show(key)?;
            let checkpoints = session("list", directory, key);
            let checkpoints = match checkpoints {
                Ok(checkpoints) => checkpoints,
                Err(error)
                    if error.downcast_ref::<io::Error>().is_some_and(|err| err.kind() == io::ErrorKind::NotFound) =>
                {
                    json!([])
                }
                Err(error) => return Err(error),
            };
            Ok(json!({"handoff": handoff, "checkpoints": checkpoints}))
        }
        _ => bail!("invalid handoff command; see asscode --help"),
    }
}

fn text(value: &std::ffi::OsStr) -> Result<&str> {
    value.to_str().context("argument must be UTF-8")
}

fn session(operation: &str, directory: &Path, argument: &str) -> Result<Value> {
    match operation {
        "capture" => {
            let document = sessions::read_export(io::stdin().lock())?;
            let mut store = sessions::Store::open(directory, true)?;
            let receipt = store.capture(argument, document)?;
            Ok(serde_json::to_value(receipt)?)
        }
        "restore" => {
            let id = argument.parse::<i64>().context("invalid checkpoint ID")?;
            sessions::Store::open(directory, false)?.restore(id)
        }
        "list" => {
            let store = sessions::Store::open(directory, false)?;
            Ok(serde_json::to_value(store.list(argument)?)?)
        }
        _ => bail!("unknown session command"),
    }
}

fn queue_command(operation: &str, directory: &Path, tail: &[std::ffi::OsString]) -> Result<Value> {
    use queue::Queue;
    match (operation, tail) {
        ("add", []) => {
            let mut bytes = Vec::new();
            const LIMIT: u64 = 128 * 1024;
            io::stdin().lock().take(LIMIT + 1).read_to_end(&mut bytes)?;
            anyhow::ensure!(bytes.len() as u64 <= LIMIT, "task definition exceeds 128 KiB");
            let task: queue::TaskSpec = serde_json::from_slice(&bytes).context("invalid task definition")?;
            let key = task.key.clone();
            let created = Queue::open(directory, true)?.add(task)?;
            Ok(json!({"key": key, "created": created}))
        }
        ("list", []) => {
            let queue = Queue::open(directory, false)?;
            let online = supervisor::online(directory)?;
            Ok(json!({"supervisor_online": online, "tasks": queue.list(online)?}))
        }
        ("events", [] | [_]) => {
            let after = tail.first().map(|arg| -> Result<i64> { Ok(text(arg)?.parse()?) }).transpose()?;
            Ok(json!(Queue::open(directory, false)?.events(after.unwrap_or(0))?))
        }
        ("receipts", [key]) => Ok(json!(Queue::open(directory, false)?.receipts(text(key)?)?)),
        ("gameplay-evidence", [key, report]) => {
            Queue::open(directory, true)?.gameplay_evidence(text(key)?, Path::new(report))
        }
        ("cancel" | "resume" | "approve" | "revise" | "archive", [key, reason]) => {
            let key = text(key)?;
            Queue::open(directory, true)?.change(key, operation, text(reason)?)?;
            Ok(json!({"key": key, "action": operation}))
        }
        _ => bail!("invalid queue command; see asscode --help"),
    }
}
