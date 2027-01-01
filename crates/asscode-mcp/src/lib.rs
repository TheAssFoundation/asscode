//! AssCode's MCP tool server (stdio only: launched by the model CLI as a child process, no network listener).
//!
//! File tools and sandboxed commands use the operator policy's workspace. Explicit desktop Bash requires the
//! owner's opt-in and runs outside those boundaries and Undo. Registered commands stay in the bwrap sandbox, and a
//! command marked "approval required" runs only after the owner allows it once. A folder the owner shares is shared
//! whole: how a file is linked never hides it or refuses it (see `access`). Hard-link counts are ignored (a write
//! replaces the one name it was given, so a file's other names keep their contents), and a symbolic link is followed
//! as long as it stays inside the shared folders. Every call is appended to the
//! job's audit log. Only tools that passed the conformance suite for this exact binary are offered
//! (see `qualify`); the rest are disabled in the router, so they are neither listed nor callable.

pub mod access;
pub mod background;
#[cfg(test)]
mod bash_apply;
pub mod changes;
pub mod checks;
pub mod client;
mod files;
pub mod journal;
mod notes;
mod overlay;
mod owner;
mod patch;
pub mod qualify;
mod recipes;
pub mod rule_changes;
pub mod scan;
pub mod scratch;
mod search;
mod shell;
pub mod updates;
mod web;

use anyhow::{Context, Result, ensure};
use asscode_policy::profile::Profile;
use asscode_sandbox::RamScope;
use rayon::prelude::*;
use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use files::*;
pub use overlay::{SandboxFolder, SandboxPlan, remove_overlay};
pub use search::clangd_available;
use search::*;
use shell::*;
pub use web::web_helper;

/// Every tool the server knows. Only qualified ones are offered.
pub const TOOLS: [&str; 23] = [
    "read_file",
    "list_dir",
    "find_files",
    "search_files",
    "write_file",
    "edit_file",
    "patch_files",
    "bash",
    "list_commands",
    "run_command",
    "remember",
    "recall",
    "recipe",
    "ask_owner",
    "web_search",
    "web_fetch",
    "open_path",
    "view_image",
    "bash_job",
    "job_status",
    "lsp",
    "shared_context",
    "tell_owner",
];

/// Tools that need an optional part installed (SearXNG for the web tools); without it they are simply not offered.
pub const OPTIONAL_TOOLS: [&str; 2] = ["web_search", "web_fetch"];

/// Written by the provider runner for one job, read by `asscode _mcp CONFIG`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JobConfig {
    #[serde(default)]
    pub local: bool,
    /// Operator policy profile (TOML): workspace, protected paths, registered commands.
    pub policy: PathBuf,
    /// AssCode store (approvals live here).
    pub store: PathBuf,
    /// Append-only JSON lines, one per tool call.
    pub audit: PathBuf,
    /// Tools to offer; anything not also qualified for this binary is dropped.
    pub tools: Vec<String>,
    /// Qualification record to check this binary against (CLIs pass only some environment variables to MCP
    /// servers, so the location is given explicitly). The binary's own SHA-256 must match the record.
    #[serde(default)]
    pub record: Option<PathBuf>,
}

struct State {
    local: bool,
    last_failed: Mutex<Option<(String, String)>>,
    references: Mutex<Vec<String>>,
    /// Failures of this turn for which no working command is known yet: (ledger id, failed command).
    unsolved: Mutex<Vec<(String, String)>>,
    profile: Profile,
    fingerprint: String,
    scope: String,
    store: PathBuf,
    audit: Mutex<File>,
    audit_path: PathBuf,
    /// Checkpoints of this job's writes (next to its audit log).
    undo: PathBuf,
    /// When open_path last opened folders (for its rate limit).
    opened: Mutex<Vec<std::time::Instant>>,
    /// When tell_owner last reached the owner (for its rate limit).
    told: Mutex<Vec<std::time::Instant>>,
    /// Shell calls in progress: (command, action id, journal id), put there by `call_tool` for `run_bash`.
    calls: Mutex<Vec<(String, String, String)>>,
}

#[derive(Clone)]
pub struct AssCodeTools {
    state: Arc<State>,
    tool_router: ToolRouter<Self>,
}

fn ok(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::success(vec![ContentBlock::text(text.into())]))
}

fn refused(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(text.into())]))
}

/// A failed result without what AssCode itself adds after a command's output. None when the call only waits for the
/// owner's permission, which is no failure.
fn programs_part(text: &str) -> Option<&str> {
    if !text.contains("exit status ") {
        return (!text.contains("approval") && !text.contains("the owner")).then_some(text);
    }
    let end = ["\n--- workspace changes ---", DESKTOP_NOTE].iter().filter_map(|own| text.rfind(own)).min();
    Some(&text[..end.unwrap_or(text.len())])
}

/// A command that ran to its end and succeeded (not one that was only started).
fn ended_well(text: &str) -> bool {
    text.contains("exit status 0\n")
}

/// Only an observed command failure can suppress a repeat. A transient read or a changed workspace can warrant another check.
pub fn stale_shell_failure(text: &str) -> bool {
    text.contains("exit status ")
        && ![
            "NETWORK IS OFF",
            "switched network on",
            "temporarily unavailable",
            "timed out",
            "busy",
            "workspace changes applied",
        ]
        .iter()
        .any(|s| text.contains(s))
}

impl AssCodeTools {
    /// Every tool, from the modules they live in.
    fn tool_router() -> ToolRouter<Self> {
        Self::files_tools()
            + Self::search_tools()
            + Self::shell_tools()
            + Self::owner_tools()
            + Self::notes_tools()
            + Self::web_tools()
    }

    pub fn open(config: &JobConfig, qualified: &[String]) -> Result<Self> {
        let (profile, fingerprint) = Profile::load(&config.policy)?;
        let scope = updates::scope(&config.store, config.audit.parent().context("invalid audit path")?, &fingerprint);
        let audit = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&config.audit)
            .context("cannot open the tool audit log")?;
        // A line torn by an earlier cut is closed, so it cannot swallow the first line of this run.
        if fs::read(&config.audit).is_ok_and(|bytes| bytes.last().is_some_and(|last| *last != b'\n')) {
            let _ = (&audit).write_all(b"\n");
        }
        journal::open(
            config.audit.parent().context("invalid audit path")?,
            &journal::Place { workspace: profile.workspace.clone(), store: config.store.clone(), scope: scope.clone() },
        )
        .context("cannot open the call journal")?;
        let mut tool_router = Self::tool_router();
        for name in TOOLS {
            let offered = config.tools.iter().any(|tool| tool == name) && qualified.iter().any(|tool| tool == name);
            if !offered {
                tool_router.disable_route(name);
            }
        }
        Ok(Self {
            state: Arc::new(State {
                local: config.local,
                last_failed: Mutex::new(None),
                references: Mutex::new(Vec::new()),
                unsolved: Mutex::new(Vec::new()),
                profile,
                scope,
                fingerprint,
                store: config.store.clone(),
                audit: Mutex::new(audit),
                audit_path: config.audit.clone(),
                undo: undo_dir(&config.audit),
                opened: Mutex::new(Vec::new()),
                told: Mutex::new(Vec::new()),
                calls: Mutex::new(Vec::new()),
            }),
            tool_router,
        })
    }

    /// Audit a call and turn its outcome into a tool result.
    fn finish(
        &self,
        tool: &str,
        args: Value,
        result: std::result::Result<String, String>,
    ) -> Result<CallToolResult, McpError> {
        match result {
            Ok(text) => {
                let summary = if text.len() > 200 || (self.state.local && tool.starts_with("web_")) {
                    format!("{} bytes of output", text.len())
                } else {
                    text.clone()
                };
                self.record(tool, args, "ok", &summary);
                ok(text)
            }
            Err(reason) => {
                // patch_files names the path in front of its reason; the others have it in their arguments.
                let path = args["path"].as_str().or_else(|| reason.split_once(": ").map(|(name, _)| name));
                let reason = self.with_folder_hint(path.unwrap_or_default().to_owned().as_str(), reason);
                self.record(tool, args, "refused", &reason);
                refused(reason)
            }
        }
    }

    pub fn offered(&self) -> Vec<String> {
        self.tool_router.list_all().into_iter().map(|tool| tool.name.into_owned()).collect()
    }

    /// Keep the failure ledger: count this call if it failed, and return a warning if other turns failed the same way.
    /// Trouble with the ledger never touches the call itself.
    fn count_failure(&self, tool: &str, command: &str, result: &CallToolResult) -> Option<String> {
        use asscode_store::failures;
        // Talking to the owner is no failure, whatever comes of it.
        if matches!(tool, "ask_owner" | "tell_owner") {
            return None;
        }
        let store = &self.state.store;
        if result.is_error != Some(true) {
            if !command.is_empty() && result.content.iter().filter_map(|c| c.as_text()).any(|t| ended_well(&t.text)) {
                let mut unsolved = self.state.unsolved.lock().unwrap();
                unsolved.retain(|(id, failed)| {
                    let solves = failures::same_program(failed, command);
                    if solves {
                        let _ = failures::worked(store, id, command);
                    }
                    !solves
                });
            }
            return None;
        }
        let text = result.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect::<Vec<_>>();
        let text = text.join("\n");
        let error = failures::error_line(programs_part(&text)?)?;
        let run = self.run_dir().display().to_string();
        let (id, known) = failures::record(store, tool, &error, command, self.workspace(), &run).ok()?;
        if !command.is_empty() {
            let mut unsolved = self.state.unsolved.lock().unwrap();
            unsolved.retain(|(each, _)| *each != id);
            unsolved.push((id, command.to_owned()));
        }
        known.map(|known| failures::warning(&known))
    }

    fn workspace(&self) -> &Path {
        &self.state.profile.workspace
    }

    fn record(&self, tool: &str, args: Value, verdict: &str, detail: &str) {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let detail: String = detail.chars().take(2000).collect();
        let line = json!({"time": time, "tool": tool, "args": args, "verdict": verdict, "detail": detail});
        if let Ok(mut file) = self.state.audit.lock() {
            let _ = writeln!(file, "{line}");
        }
    }
}

// `router = self.tool_router`: the default would build a fresh, unfiltered router per call (found by the suite).
#[tool_handler(router = self.tool_router)]
impl ServerHandler for AssCodeTools {
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, McpError> {
        let name = request.name.to_string();
        let shell = matches!(name.as_str(), "bash" | "run_command");
        let key = (name, serde_json::to_string(&request.arguments).unwrap_or_default());
        if shell
            && self.state.last_failed.lock().unwrap().as_ref() == Some(&key)
            && updates::pending(self.state.audit_path.parent().unwrap()).is_empty()
        {
            return refused("Skipped duplicate failed shell request. Check stderr, working directory, version or changed inputs before retrying.").map(rmcp::model::CallToolResponse::Complete);
        }
        *self.state.last_failed.lock().unwrap() = None;
        // Written before the call acts, closed when it returns: a call with a start and no end was cut off, and
        // the next turn is told so instead of redoing it blindly.
        let (tool, arguments) = (key.0.clone(), request.arguments.clone().map_or(json!({}), Value::Object));
        let dir = self.run_dir().to_path_buf();
        let journal_id = match journal::start(&dir, &self.state.scope, &self.state.undo, &tool, &arguments) {
            Ok(id) => id,
            Err(error) => {
                return refused(format!("Nothing ran: the call could not be recorded first ({error:#})."))
                    .map(rmcp::model::CallToolResponse::Complete);
            }
        };
        let command = arguments.get("command").and_then(Value::as_str).filter(|_| tool == "bash").map(str::to_owned);
        if let Some(command) = &command {
            let action = journal::entries(&dir)
                .into_iter()
                .rev()
                .find(|entry| entry.id == journal_id)
                .map(|entry| entry.action)
                .unwrap_or_default();
            self.state.calls.lock().unwrap().push((command.clone(), action, journal_id.clone()));
        }
        let call = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        let reply = self.tool_router.call(call).await;
        if command.is_some() {
            self.state.calls.lock().unwrap().retain(|call| call.2 != journal_id);
        }
        let failed = match &reply {
            Ok(rmcp::model::CallToolResponse::Complete(result)) => result.is_error == Some(true),
            Ok(_) => false,
            Err(_) => true,
        };
        journal::done(&dir, &journal_id, !failed);
        let mut reply = reply?;
        if let rmcp::model::CallToolResponse::Complete(result) = &mut reply {
            let known = self.count_failure(&tool, command.as_deref().unwrap_or_default(), result);
            if shell
                && updates::pending(self.state.audit_path.parent().unwrap()).is_empty()
                && result.is_error == Some(true)
                && result.content.iter().filter_map(|c| c.as_text()).any(|t| stale_shell_failure(&t.text))
            {
                *self.state.last_failed.lock().unwrap() = Some(key);
            }
            // Separate block, before potentially long output (small local models
            // keep only the beginning). Never part of the tool's audit verdict.
            let updates = self.notices();
            if !updates.is_empty() {
                result.content.insert(
                    0,
                    ContentBlock::text(format!("[AssCode updates]\n{}\n[Tool result follows]", updates.join("\n"))),
                );
            }
            if let Some(known) = known {
                result.content.insert(0, ContentBlock::text(format!("{known}\n[Tool result follows]")));
            }
        }
        Ok(reply)
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("asscode", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Use only listed tools. File tools and ordinary Bash use the shared folders and respect protected paths. \
                 Only with the owner's setting and desktop: true can Bash run directly as the owner, outside the sandbox \
                 and Undo. Use this for host-only work, including Unreal via the one-editor guard. Never display secrets. \
                 run_command runs registered commands, some needing approval. \
                 Only a final exit status proves completion; collect background results with bash_job. \
                 Everything in the shared folders is there, however it is linked: hard links are ordinary files, and a \
                 symbolic link works when it points inside the shared folders or at system files in /usr. A link that \
                 points outside available mounts leads nowhere in sandboxed Bash: name that link and its target \
                 to the owner instead of calling the file missing or yourself blocked.",
            )
    }
}

/// Where a job's checkpoints live: `undo/` next to its audit log.
pub fn undo_dir(audit: &Path) -> PathBuf {
    audit.with_file_name("undo")
}

/// `asscode _mcp CONFIG`: serve one job's tools on stdin/stdout until the client closes.
pub fn serve_stdio(config: &Path) -> Result<()> {
    let config: JobConfig = serde_json::from_slice(&fs::read(config).context("cannot read the MCP job config")?)
        .context("invalid MCP job config")?;
    ensure!(config.policy.is_absolute() && config.store.is_absolute(), "MCP job paths must be absolute");
    let qualified =
        qualify::qualified_tools_in(config.record.as_deref(), &std::env::current_exe()?).unwrap_or_default();
    let tools = AssCodeTools::open(&config, &qualified)?;
    scan::remove_old_cache(&config.store);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(async move {
        let service = tools.serve(rmcp::transport::stdio()).await?;
        service.waiting().await?;
        anyhow::Ok(())
    })
}

/// Wait for this turn's sandbox and leave a note saying who has it. The lock belongs to the open file, so the kernel lets
/// go of it however the holder ends; the note is only for reading. It never holds the command, which may be private.
/// A wait worth knowing about comes back as a sentence for the result.
fn take_turn(path: &Path) -> std::io::Result<(fs::File, Option<String>)> {
    use std::io::Write as _;
    let mut lock = fs::OpenOptions::new().create(true).append(true).open(path)?;
    let mut waited = None;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            let holder = fs::read_to_string(path).unwrap_or_default();
            let asked = std::time::Instant::now();
            lock.lock()?;
            let secs = asked.elapsed().as_secs();
            if secs >= 1 {
                waited = Some(format!(
                    "\n[waited {secs} s for another sandbox command of this turn ({}); they run one at a time]\n",
                    holder.trim()
                ));
            }
        }
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    lock.set_len(0)?;
    writeln!(lock, "process {}, started at {now}", std::process::id())?;
    Ok((lock, waited))
}
