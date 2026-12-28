mod automatic;
use anyhow::{Context, Result, bail, ensure};
use asscode_core::{
    queue::{Priority, Queue, Step, Task, TaskKind, TaskSpec},
    supervisor,
};
use asscode_store::{approvals::Approvals, handoffs::Handoffs, sessions};
pub use automatic::LEVELS;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

/// Work in progress, for the title bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Busy {
    pub jobs: usize,
    pub chats: usize,
}

impl Busy {
    pub fn any(&self) -> bool {
        self.jobs + self.chats > 0
    }

    /// "1 job and 2 chat answers in progress".
    pub fn describe(&self) -> String {
        let plural = |count: usize, one: &str, many: &str| format!("{count} {}", if count == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.jobs > 0 {
            parts.push(plural(self.jobs, "job", "jobs"));
        }
        if self.chats > 0 {
            parts.push(plural(self.chats, "chat answer", "chat answers"));
        }
        format!("{} in progress", parts.join(" and "))
    }
}

pub enum Action {
    Service(bool),
    Local {
        title: String,
        prompt: String,
        provider: String,
        model: String,
        priority: i32,
        repository: Option<PathBuf>,
        reviewer: Option<asscode_providers::Provider>,
        /// Brief file the job was made from; links the task to its handoff when the brief is registered.
        brief: Option<String>,
        /// Give the model AssCode's qualified tools in the open policy's workspace.
        use_tools: bool,
    },
    TaskJson(String),
    TaskDecision {
        key: String,
        decision: String,
        reason: String,
    },
    Attach {
        key: String,
        path: String,
    },
    Approval {
        key: String,
        allow: bool,
        reason: String,
    },
    /// The folder that holds the high (0), normal (1) or low (2) priority briefs; None clears it.
    PriorityFolder {
        level: usize,
        folder: Option<String>,
    },
    /// The "Automatic self assign" switch.
    AutoAssign(bool),
    /// Provider and model for automatic work; None takes the plan with the most left.
    AutoModel(Option<(String, String)>),
    Capture {
        key: String,
        path: String,
    },
    Session(String),
    /// The Folders page changed the managed policy: open it (Some) or, with no folders left, close it (None).
    Folders(Option<String>),
    /// Remember the "Let it use AssCode tools" choice for the next job.
    RememberTools(bool),
    /// Stop the supervisor this window started, unless it still has work.
    Shutdown,
    /// Undo the selected task's checkpointed file changes (newest first; refuses on conflicts).
    Undo {
        key: String,
    },
}

/// Desktop settings kept in the store: handoff roots and the last policy, so nothing has to be entered twice.
#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Settings {
    handoff_roots: Vec<String>,
    policy: Option<String>,
    /// The owner's folders of high, normal and low priority briefs: what the Handoffs page shows and what automatic
    /// assignment works through.
    priority_folders: [Option<String>; 3],
    /// "Automatic self assign" is on.
    auto_assign: bool,
    /// The provider and model the owner allows for it (None: the plan with the most left).
    auto_model: Option<(String, String)>,
    /// The owner switched "Let it use AssCode tools" off in New job (tools are on by default: they are what AssCode
    /// is for). A new field name, so the old off-by-default value is not carried over.
    tools_off: bool,
}

/// Work queue (active), Review (needs you) and History (done) are three views of the same task queue.
pub const PAGE_QUEUE: i32 = 0;
pub const PAGE_REVIEW: i32 = 5;
pub const PAGE_HISTORY: i32 = 6;
pub const PAGE_SETTINGS: i32 = 7;
pub const PAGE_CHAT: i32 = 8;
pub const PAGE_MEMORY: i32 = 9;
pub const PAGE_USAGE: i32 = 10;
pub const PAGE_GITHUB: i32 = 11;
pub const PAGE_FAILURES: i32 = 12;

pub fn is_task_page(page: i32) -> bool {
    matches!(page, PAGE_QUEUE | PAGE_REVIEW | PAGE_HISTORY)
}

fn page_of(state: &str) -> i32 {
    match state {
        "queued" | "starting" | "running" => PAGE_QUEUE,
        "approved" | "archived" | "cancelled" => PAGE_HISTORY,
        _ => PAGE_REVIEW, // waiting_review, needs_revision, blocked, paused, failed
    }
}

/// A brief's review page: the newest HTML file among its evidence in the handoff ledger that still exists (read live,
/// so a page added by `handoff submit` shows at once).
fn review_page(root: &Path, file: &str) -> Option<PathBuf> {
    let bytes = fs::read(root.join(".handoffs/ledger.json")).ok()?;
    let ledger: Value = serde_json::from_slice(&bytes).ok()?;
    let entry = ledger["entries"].as_array()?.iter().find(|entry| entry["file"].as_str() == Some(file))?;
    entry["evidence"]
        .as_array()?
        .iter()
        .rev()
        .filter_map(Value::as_str)
        .filter(|path| path.to_ascii_lowercase().ends_with(".html"))
        .map(PathBuf::from)
        .find(|path| path.is_absolute() && path.is_file())
}

/// The nearest folder at or above `path` that holds a handoff ledger.
fn ledger_root(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|dir| dir.join(".handoffs/ledger.json").is_file()).map(Path::to_path_buf)
}

#[derive(Clone, Default, PartialEq)]
pub struct Row {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub state: String,
}

#[derive(Clone, Default, PartialEq)]
pub struct View {
    pub rows: Vec<Row>,
    pub selection: String,
    pub title: String,
    pub subtitle: String,
    pub detail: String,
    pub online: bool,
    pub running: i32,
    pub queued: i32,
    pub review: i32,
    pub can_review: bool,
    pub branch: bool,
    pub can_archive: bool,
    pub can_resume: bool,
    pub can_steer: bool,
    pub can_cancel: bool,
    pub can_attach: bool,
    pub can_decide: bool,
    /// Saved conversation checkpoints of the selected handoff: (id, label).
    pub checkpoints: Vec<(String, String)>,
    /// Ledger key of the selected brief when it is registered (conversations are saved under it).
    pub handoff_key: String,
    /// The high, normal and low priority folders (empty when not chosen).
    pub priority_folders: [String; 3],
    pub auto_model: Option<(String, String)>,
    pub auto_on: bool,
    pub auto_status: String,
    /// Text and name of the selected brief file, also while one of its conversations is shown.
    pub brief_text: String,
    pub brief_name: String,
    /// The open policy profile (the workspace AssCode tools work in), when one is open.
    pub policy_path: String,
    /// The open policy's workspace folder (empty without a policy).
    pub workspace: String,
    /// The owner's last choice for "Let it use AssCode tools".
    pub use_tools: bool,
    /// Plan-limit bars from the Usage Meter, shown in the sidebar and on the Usage page.
    pub meters: Vec<asscode_providers::admission::Meter>,
    /// The selected task has file changes that can still be undone (count).
    pub undoable: usize,
    /// A finished model job that can be continued as a chat.
    pub can_continue: bool,
    /// Videos the selected job made (for the system video player).
    pub videos: usize,
    /// The review page (HTML) of the selected job's brief or the selected brief, from the handoff ledger's evidence.
    pub review_page: String,
}

pub struct Backend {
    pub page: i32,
    pub selection: String,
    pub starting: bool,
    /// The owner pressed Stop: do not start the supervisor again on our own until they press Start.
    pub owner_stopped: bool,
    store: PathBuf,
    service: Option<Child>,
    transcript: Option<(String, String)>,
    /// The open task's file changes, so a refresh does not read them all again.
    changes: std::cell::RefCell<asscode_mcp::changes::Seen>,
    policy: Option<(String, String)>,
    settings: Settings,
    auto_status: String,
    pub providers: Vec<asscode_providers::Status>,
    /// Off only for tests that queue real jobs (ASSCODE_DESKTOP_NO_AUTOSTART), read once when the window opens.
    pub(crate) autostart_enabled: bool,
}

impl Backend {
    pub fn open(store: PathBuf) -> Result<Self> {
        if let Some(parent) = store.parent().filter(|path| !path.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        Queue::open(&store, true)?;
        let store = store.canonicalize()?;
        let settings = fs::read(store.join("desktop-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut backend = Self {
            page: 0,
            selection: String::new(),
            starting: false,
            owner_stopped: false,
            store,
            service: None,
            transcript: None,
            changes: Default::default(),
            policy: None,
            settings,
            providers: Vec::new(),
            auto_status: String::new(),
            autostart_enabled: std::env::var_os("ASSCODE_DESKTOP_NO_AUTOSTART").is_none(),
        };
        if backend.settings.handoff_roots.is_empty()
            && let Some(root) = default_handoff_root()
        {
            backend.settings.handoff_roots.push(root);
            let _ = backend.save_settings();
        }
        // The Folders page manages one policy: the one that was open moves over once, and from then on it is the one.
        if let Ok(places) = crate::folders::Places::from_env() {
            let open = backend.settings.policy.clone().map(PathBuf::from);
            if let Ok(Some(managed)) = crate::folders::migrate(&places, open.as_deref()) {
                backend.settings.policy = Some(managed.to_string_lossy().into_owned());
                let _ = backend.save_settings();
            } else if places.policy.is_file() && backend.settings.policy.as_deref() != places.policy.to_str() {
                backend.settings.policy = Some(places.policy.to_string_lossy().into_owned());
                let _ = backend.save_settings();
            }
        }
        if let Some(path) = backend.settings.policy.clone() {
            let _ = backend.open_policy(path);
        }
        Ok(backend)
    }

    fn save_settings(&self) -> Result<()> {
        let path = self.store.join("desktop-settings.json");
        let temporary = self.store.join("desktop-settings.json.new");
        let _ = fs::remove_file(&temporary);
        private_file(&temporary, &serde_json::to_vec_pretty(&self.settings)?)?;
        fs::rename(temporary, path)?;
        Ok(())
    }

    /// Re-import every remembered handoff root (read-only). Missing roots are skipped.
    pub fn import_roots(&self) -> Result<usize> {
        let mut total = 0;
        for root in &self.settings.handoff_roots {
            if Path::new(root).join(".handoffs/ledger.json").is_file() {
                total += Handoffs::open(&self.store, true)?.import(Path::new(root))?;
            }
        }
        Ok(total)
    }

    pub fn detect_providers(&mut self) -> Result<()> {
        let config = asscode_providers::Config::load()?;
        self.providers = asscode_providers::detect(&config);
        Ok(())
    }

    /// Whether a supervisor owns this store right now (a lock check, cheap enough for every tick).
    pub fn supervisor_online(&self) -> bool {
        supervisor::online(&self.store).unwrap_or(false)
    }

    /// The supervisor should run while the app is open: start it again when it went away without the owner pressing
    /// Stop (for example the previous window's supervisor finishing its shutdown just after this window opened).
    pub fn keep_running(&mut self) -> Result<Option<String>> {
        if !self.autostart_enabled || self.owner_stopped || self.starting || supervisor::online(&self.store)? {
            return Ok(None);
        }
        self.autostart()
    }

    /// Start the supervisor if no supervisor owns this store yet.
    pub fn autostart(&mut self) -> Result<Option<String>> {
        // Tests that queue real jobs switch this off so nothing is sent to a provider.
        if !self.autostart_enabled {
            return Ok(Some("Supervisor autostart is off (ASSCODE_DESKTOP_NO_AUTOSTART).".into()));
        }
        if self.starting || supervisor::online(&self.store)? {
            return Ok(None);
        }
        self.apply(Action::Service(true)).map(Some)
    }

    fn open_policy(&mut self, path: String) -> Result<()> {
        self.policy = None;
        let (profile, digest) = asscode_policy::profile::Profile::load(Path::new(&path))?;
        let content = pretty(&json!({"workspace": profile.workspace, "protected": profile.protected,
                                     "exact_commands": profile.commands, "revision": digest}))?;
        self.policy = Some((path, content));
        Ok(())
    }

    pub fn navigate(&mut self, page: i32) {
        self.page = page;
        self.selection.clear();
        self.transcript = None;
    }

    pub fn select(&mut self, key: String) {
        self.transcript = None;
        self.selection = key;
    }

    /// The registered ledger entry for a brief file: (key, title, status).
    fn registered(&self, file: &Path) -> Option<(String, String, String)> {
        let root = ledger_root(file.parent()?)?.canonicalize().ok()?;
        let relative = file.strip_prefix(&root).ok()?.to_str()?.to_owned();
        let store = optional_store(|| Handoffs::open(&self.store, false)).ok()??;
        let entries = serde_json::to_value(store.list().ok()?).ok()?;
        entries.as_array()?.iter().find_map(|entry| {
            (entry["source_root"].as_str() == root.to_str() && entry["file"].as_str() == Some(&relative))
                .then(|| (string(entry, "key"), string(entry, "title"), string(entry, "status")))
        })
    }

    pub fn lifecycle_notice(&mut self) -> Result<Option<String>> {
        let Some(service) = &mut self.service else {
            return Ok(None);
        };
        if let Some(status) = service.try_wait()? {
            self.service = None;
            self.starting = false;
            ensure!(status.success(), "supervisor exited with {status}");
            return Ok(Some("Supervisor stopped.".into()));
        }
        if self.starting && supervisor::online(&self.store)? {
            self.starting = false;
            return Ok(Some("Supervisor online.".into()));
        }
        Ok(None)
    }

    pub fn apply(&mut self, action: Action) -> Result<String> {
        match action {
            Action::Service(true) => {
                self.owner_stopped = false;
                ensure!(
                    !self.starting && !supervisor::online(&self.store)?,
                    "supervisor is already online or starting"
                );
                // Tests run from the test harness, so they name the desktop binary that serves as supervisor.
                let exe = std::env::var_os("ASSCODE_SUPERVISOR_EXE")
                    .map(PathBuf::from)
                    .map_or_else(asscode_sandbox::spawn::this_program, Ok)?;
                self.service = Some(
                    Command::new(exe)
                        .arg("--supervise")
                        .arg(&self.store)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()?,
                );
                self.starting = true;
                Ok("Starting supervisor…".into())
            }
            Action::Service(false) => {
                self.owner_stopped = true;
                supervisor::request_stop(&self.store)?;
                Ok("Graceful shutdown requested.".into())
            }
            Action::Local { title, prompt, provider, model, priority, brief, use_tools, repository, reviewer } => {
                let handoff = brief.as_deref().map(|path| {
                    self.registered(Path::new(path)).map(|(key, ..)| key).unwrap_or_else(|| format!("file:{path}"))
                });
                let policy = if use_tools {
                    let path = self
                        .settings
                        .policy
                        .clone()
                        .context("add a folder on the Folders page first: models work only in your folders")?;
                    Some(PathBuf::from(path))
                } else {
                    None
                };
                self.local(title, prompt, provider, model, priority, repository, reviewer, handoff, policy, false)
            }
            Action::Undo { key } => {
                ensure!(
                    is_task_page(self.page) && self.selection == key,
                    "task selection changed; choose the task again"
                );
                let report = asscode_core::isolation::undo_task(&self.store, &key)?;
                let (restored, removed) = (report.restored.len(), report.removed.len());
                Ok(format!("Undone: {restored} file(s) restored, {removed} created file(s) removed."))
            }
            Action::Shutdown => {
                let owned = self.service.is_some();
                if !owned || !supervisor::online(&self.store)? {
                    return Ok("Nothing to stop.".into());
                }
                let busy = Queue::open(&self.store, false)?
                    .list(true)?
                    .iter()
                    .any(|task| matches!(task.state.as_str(), "queued" | "starting" | "running"));
                if busy {
                    return Ok("Supervisor keeps running for queued work.".into());
                }
                supervisor::request_stop(&self.store)?;
                Ok("Supervisor stopping.".into())
            }
            Action::TaskJson(text) => {
                ensure!(text.len() <= 128 * 1024, "task JSON exceeds 128 KiB");
                let spec: TaskSpec = serde_json::from_str(&text).context("invalid AssCode task JSON")?;
                ensure!(
                    spec.steps.iter().all(|step| matches!(step, Step::Intern { .. } | Step::Provider { .. })),
                    "the desktop queues model jobs only"
                );
                self.enqueue(spec)
            }
            Action::TaskDecision { key, decision, reason } => {
                ensure!(
                    is_task_page(self.page) && self.selection == key,
                    "task selection changed; choose the task again"
                );
                if decision == "steer" {
                    let queue = Queue::open(&self.store, false)?;
                    let attempt = asscode_mcp::changes::task_attempts(&self.store, &key).pop().context("no attempt")?;
                    let task = queue.list(true)?.into_iter().find(|t| t.key == key).context("no task")?;
                    ensure!(can_steer(&task, &attempt), "this step is no longer taking corrections");
                    asscode_mcp::updates::steer(&attempt, &reason)?;
                    return Ok("Correction saved. Delivery status is in the job details.".into());
                }
                if matches!(decision.as_str(), "merge" | "discard") {
                    let queue = Queue::open(&self.store, false)?;
                    ensure!(
                        self.page == PAGE_REVIEW
                            && queue.list(true)?.iter().any(|t| t.key == key
                                && matches!(t.state.as_str(), "waiting_review" | "failed" | "blocked" | "paused")),
                        "select a finished job in Review"
                    );
                    let dir = asscode_mcp::changes::task_attempts(&self.store, &key).pop().context("no attempt")?;
                    ensure!(
                        decision != "merge"
                            || dir.join("exit.json").is_file()
                                && queue.list(true)?.iter().any(|t| t.key == key && t.state == "waiting_review"),
                        "only successful jobs can merge"
                    );
                    return asscode_core::isolation::Review::load(&dir)?.decide(&dir, decision == "merge");
                }
                Queue::open(&self.store, true)?.change(&key, &decision, &reason)?;
                // Say where the job went, so it does not look like it vanished (the Approvals page is for rule
                // changes and commands, not jobs).
                Ok(match decision.as_str() {
                    "approve" => "Approved. The job is now in History.".to_owned(),
                    "archive" => "Archived. The job is now in History.".to_owned(),
                    "cancel" => "Cancel requested. A finished or stopped job goes to History.".to_owned(),
                    "revise" => {
                        "Revision queued with your feedback. The previous attempt is in the evidence page.".to_owned()
                    }
                    "resume" => "Queued again: the job is back in the Work queue.".to_owned(),
                    other => format!("Decision recorded: {other}."),
                })
            }
            Action::Attach { key, path } => {
                ensure!(
                    is_task_page(self.page) && self.selection == key,
                    "task selection changed; choose the task again"
                );
                Queue::open(&self.store, true)?.gameplay_evidence(&key, Path::new(&path))?;
                Ok("All six gameplay gates verified. Ready for review.".into())
            }
            Action::Approval { key, allow, reason } => {
                ensure!(self.page == 2 && self.selection == key, "command selection changed; choose it again");
                // A model's proposed change to a rule file (AGENTS.md, CLAUDE.md): Allow applies it, Deny drops it.
                if let Some(id) = key.strip_prefix("rule:") {
                    let outcome = asscode_mcp::rule_changes::decide(&self.store, id, allow)?;
                    return Ok(if allow {
                        outcome.note
                    } else {
                        "Rule change denied; the rule file is unchanged.".into()
                    });
                }
                Approvals::open(&self.store, true)?.decide(key.parse()?, allow, &reason)?;
                Ok(if allow { "One-use approval recorded." } else { "Request denied." }.into())
            }
            Action::AutoAssign(on) => self.set_auto(on),
            Action::AutoModel(choice) => self.set_auto_model(choice),
            Action::PriorityFolder { level, folder } => self.assign_folder(level, folder),
            Action::Capture { key, path } => {
                ensure!(
                    !key.trim().is_empty(),
                    "select a registered brief; the conversation is saved under its ledger entry"
                );
                let export = sessions::read_export(File::open(&path).context("cannot open session export")?)?;
                let receipt = sessions::Store::open(&self.store, true)?.capture(key.trim(), export)?;
                let receipt = serde_json::to_value(receipt)?;
                let id = receipt["checkpoint_id"].as_i64().context("missing checkpoint ID")?;
                self.open_session(id)?;
                Ok(format!("Saved checkpoint {id}."))
            }
            Action::Session(id) => {
                let id = id.trim().parse().context("choose a saved checkpoint")?;
                self.open_session(id)?;
                Ok(format!("Opened checkpoint {id}."))
            }
            Action::Folders(Some(path)) => {
                self.open_policy(path.clone())?;
                self.settings.policy = Some(path);
                self.save_settings()?;
                Ok("Folders saved. New chats and jobs work in them.".into())
            }
            Action::Folders(None) => {
                self.policy = None;
                self.settings.policy = None;
                self.save_settings()?;
                Ok("No folders left: models get no AssCode tools until you add one.".into())
            }
            Action::RememberTools(on) => {
                self.settings.tools_off = !on;
                self.save_settings()?;
                Ok(String::new())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn local(
        &mut self,
        title: String,
        prompt: String,
        provider: String,
        model: String,
        priority: i32,
        repository: Option<PathBuf>,
        reviewer: Option<asscode_providers::Provider>,
        handoff_key: Option<String>,
        policy: Option<PathBuf>,
        automatic: bool,
    ) -> Result<String> {
        ensure!(!title.trim().is_empty() && title.len() <= 512, "enter a job title (up to 512 bytes)");
        ensure!(!prompt.trim().is_empty() && prompt.len() <= 64 * 1024, "enter a job prompt (up to 64 KiB)");
        let provider = asscode_providers::Provider::parse(&provider)?;
        let status = self
            .providers
            .iter()
            .find(|status| status.provider == provider.id())
            .context("providers are still being detected; try again in a moment")?;
        ensure!(status.available, "{} is unavailable: {}", status.label, status.note);
        ensure!(status.models.contains(&model), "choose one of {}'s models", status.label);
        let priority = match priority {
            0 => Priority::High,
            1 => Priority::Normal,
            2 => Priority::Low,
            _ => bail!("select a priority"),
        };
        let folder = self.store.join("desktop-inputs");
        asscode_store::storage::private_dir(&folder, true)?;
        let prefix = if automatic { asscode_core::queue::AUTO_HANDOFF } else { "desktop-" };
        let key =
            format!("{prefix}{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos());
        let prompt_file = folder.join(format!("{key}.txt"));
        let result = (|| {
            private_file(&prompt_file, prompt.as_bytes())?;
            let spec = TaskSpec {
                key,
                title: title.trim().to_owned(),
                priority,
                handoff_key,
                resources: vec![],
                after: vec![],
                steps: vec![Step::Provider {
                    provider,
                    model: (model != "default").then_some(model),
                    prompt: prompt_file.clone(),
                    timeout_secs: 900,
                    repository,
                    reviewer,
                    policy,
                }],
                kind: TaskKind::General,
                gameplay: None,
            };
            if automatic {
                let key = spec.key.clone();
                ensure!(Queue::open(&self.store, true)?.add(spec)?, "Already assigned");
                Ok(key)
            } else {
                self.enqueue(spec)
            }
        })();
        if result.is_err() {
            // These names were generated for this submission, outside model workspaces.
            if let Err(error) = fs::remove_file(prompt_file)
                && error.kind() != ErrorKind::NotFound
            {
                return Err(error).context("could not clean up failed job submission");
            }
        }
        result
    }

    fn enqueue(&mut self, spec: TaskSpec) -> Result<String> {
        let key = spec.key.clone();
        let created = Queue::open(&self.store, true)?.add(spec)?;
        self.selection = key;
        Ok(if created { "Task queued." } else { "Task already exists." }.into())
    }

    fn open_session(&mut self, id: i64) -> Result<()> {
        let export = sessions::Store::open(&self.store, false)?.restore(id)?;
        let label =
            export["info"]["title"].as_str().or_else(|| export["info"]["id"].as_str()).unwrap_or("Saved session");
        self.transcript = Some((format!("Checkpoint {id} · {label}"), transcript(&export)?));
        Ok(())
    }

    /// What is working right now: jobs being started or run, and chats waiting for an answer (for the title bar's
    /// progress bar). Cheap enough to ask every refresh.
    pub fn busy(&self) -> Busy {
        let jobs = Queue::open(&self.store, false)
            .and_then(|queue| queue.list(true))
            .map(|tasks| tasks.iter().filter(|task| matches!(task.state.as_str(), "starting" | "running")).count())
            .unwrap_or(0);
        let chats = asscode_core::chat::list(&self.store)
            .iter()
            .filter(|chat| asscode_core::chat::running(&self.store, &chat.id).is_some())
            .count();
        Busy { jobs, chats }
    }

    pub fn view(&self) -> Result<View> {
        let online = supervisor::online(&self.store)?;
        let mut view = View {
            online,
            selection: self.selection.clone(),
            policy_path: self.settings.policy.clone().unwrap_or_default(),
            workspace: self
                .settings
                .policy
                .as_deref()
                .and_then(|path| asscode_policy::profile::Profile::load(Path::new(path)).ok())
                .map(|(profile, _)| profile.describe())
                .unwrap_or_default(),
            use_tools: !self.settings.tools_off,
            meters: asscode_providers::admission::meters(),
            ..View::default()
        };
        match self.page {
            PAGE_QUEUE | PAGE_REVIEW | PAGE_HISTORY => self.queue_view(&mut view)?,
            1 => self.handoff_view(&mut view)?,
            2 => self.approval_view(&mut view)?,
            3 => view.title = "Folders".into(),
            PAGE_GITHUB => view.title = "GitHub".into(),
            PAGE_USAGE => {
                view.title = "Usage".into();
                view.subtitle = "Included plan allowance, as each provider reports it · Usage Meter".into();
                for p in [asscode_providers::Provider::Claude, asscode_providers::Provider::OpenAi] {
                    let verdict = match asscode_providers::admission::admit_quietly(p) {
                        Ok(()) => "jobs are admitted".to_string(),
                        Err(reason) => format!("jobs are refused: {reason:#}"),
                    };
                    view.detail.push_str(&format!("{}: {verdict}\n", p.label()));
                }
                view.detail.push_str(&format!(
                    "\nReserve: a job starts only while every window has at least {}% left.\n",
                    asscode_providers::Config::load()?.min_remaining_percent
                ));
            }
            PAGE_SETTINGS => view.title = "Settings".into(),
            PAGE_CHAT => view.title = "Chat".into(),
            PAGE_MEMORY => view.title = "Memory".into(),
            PAGE_FAILURES => view.title = "Failures".into(),
            _ => bail!("unrecognized desktop view"),
        }
        Ok(view)
    }

    fn queue_view(&self, view: &mut View) -> Result<()> {
        let queue = Queue::open(&self.store, false)?;
        let all = queue.list(view.online)?;
        for task in &all {
            view.running += i32::from(matches!(task.state.as_str(), "running" | "starting"));
            view.queued += i32::from(task.state == "queued");
            view.review += i32::from(page_of(&task.state) == PAGE_REVIEW);
        }
        let tasks: Vec<_> = all.into_iter().filter(|task| page_of(&task.state) == self.page).collect();
        for task in &tasks {
            view.rows.push(Row {
                key: task.key.clone(),
                title: task.title.clone(),
                subtitle: format!("{}/{} steps", task.next_step, task.step_count),
                state: display_state(&task.state),
            });
        }
        let Some(task) = tasks.iter().find(|task| task.key == self.selection) else {
            view.title = "Task details".into();
            view.detail = match (tasks.is_empty(), self.page) {
                (true, PAGE_QUEUE) => {
                    "Nothing is being worked on. Queue a brief from Handoffs, or start a New job.".into()
                }
                (true, PAGE_REVIEW) => {
                    "Nothing needs you right now. Finished, blocked and failed tasks land here.".into()
                }
                (true, _) => "Approved and archived tasks are kept here.".into(),
                (false, _) => "Select a task to see its live state, its answer and recent decisions.".into(),
            };
            return Ok(());
        };
        view.title = task.title.clone();
        view.subtitle = task_status(task);
        let state = task.state.as_str();
        view.can_review = state == "waiting_review";
        view.can_archive = state == "approved";
        view.can_resume = state == "needs_revision"
            || (matches!(state, "paused" | "blocked" | "failed") && task.next_step < task.step_count);
        view.can_cancel = !task.cancel_requested
            && matches!(
                state,
                "queued"
                    | "starting"
                    | "running"
                    | "paused"
                    | "blocked"
                    | "failed"
                    | "waiting_review"
                    | "needs_revision"
            );
        view.can_attach =
            task.gameplay && matches!(state, "blocked" | "waiting_review") && task.next_step == task.step_count;
        view.detail = format!("{}\n\n", task.reason);
        if let Some(key) = &task.handoff_key
            && let Some(store) = optional_store(|| Handoffs::open(&self.store, false))?
            && let Ok(entry) = store.show(key)
        {
            let entry = serde_json::to_value(entry)?;
            view.detail.push_str(&format!("Brief: {} ({})\n\n", string(&entry, "title"), string(&entry, "file")));
            if let Some(page) = review_page(
                Path::new(&string(&entry, "source_root")),
                entry["entry"]["file"].as_str().unwrap_or_default(),
            ) {
                view.review_page = page.to_string_lossy().into_owned();
            }
        }
        // Provider jobs: the live transcript of the newest attempt, or why it stopped.
        if let Some(attempt) = asscode_providers::attempt_dirs(&self.store.join("attempts"))
            .into_iter()
            .rev()
            .find(|dir| fs::read_to_string(dir.join("task")).is_ok_and(|key| key == task.key))
        {
            view.can_steer = can_steer(task, &attempt);
            if let Some(status) = asscode_mcp::updates::status(&attempt) {
                view.detail.insert_str(0, &format!("{status}\n\n"));
            }
            for (file, label) in [
                ("feedback.txt", "Revision requests"),
                ("usage.txt", "Usage"),
                ("review/usage.txt", "Review usage"),
                ("plan.json", "Plan"),
                ("exit.json", "Job result"),
                ("review.txt", "Independent review"),
                ("decision", "Branch decision"),
                ("branch-error.txt", "Branch recovery"),
                ("branch.diff", "Branch diff"),
            ] {
                if file == "review.txt" && attempt.join("undo-after-review").exists() {
                    view.detail.push_str("Earlier review predates Undo. Inspect the current diff.\n");
                }
                if let Ok(text) = fs::read_to_string(attempt.join(file)) {
                    let text = if file == "plan.json" { plan_checklist(&text).unwrap_or(text) } else { text };
                    view.detail.push_str(&format!("{label}\n{text}\n\n"));
                }
            }
            view.branch = self.page == PAGE_REVIEW
                && attempt.join("branch.diff").exists()
                && !attempt.join("decision").exists()
                && matches!(state, "waiting_review" | "failed" | "blocked" | "paused");
            if view.can_review {
                let summary = asscode_core::checks::review_message(&attempt);
                view.detail.insert_str(0, &format!("{summary}\n\n"));
            }
            if let Ok(reason) = fs::read_to_string(attempt.join("reason.txt")) {
                let prefix = if state == "paused" { "" } else { "Stopped: " };
                view.detail.push_str(&format!("{prefix}{}\n\n", reason.trim()));
            }
            if let Ok(bytes) = fs::read(attempt.join("result.json"))
                && let Ok(result) = serde_json::from_slice::<serde_json::Value>(&bytes)
            {
                let chosen = result["model"].as_str().unwrap_or("default");
                let used =
                    result["model_used"].as_str().map(|used| format!(", the CLI reported {used}")).unwrap_or_default();
                let tools = if result["tools"].is_null() { "without AssCode tools" } else { "with AssCode tools" };
                view.detail.push_str(&format!(
                    "Ran on {} · model {chosen}{used} · {tools}\n\n",
                    result["provider"].as_str().unwrap_or("?")
                ));
            }
            view.videos = asscode_core::evidence::videos(&self.store, &task.key).len();
            let attempts = asscode_mcp::changes::task_attempts(&self.store, &task.key);
            let open = asscode_mcp::changes::undo_scope(&attempts);
            view.can_continue = !attempt.join("isolation.json").exists()
                && !matches!(task.state.as_str(), "queued" | "starting" | "running")
                && attempts.iter().any(|dir| dir.join("result.json").is_file());
            // File changes across all of this task's attempts, as diffs.
            let mut changes = Vec::new();
            let folders: Vec<PathBuf> = attempts.iter().map(|dir| dir.join("undo")).collect();
            let mut seen = self.changes.borrow_mut();
            seen.keep(&folders);
            for (index, undo) in folders.iter().enumerate() {
                let batch = seen.changes(undo).to_vec();
                if index >= attempts.len() - open.len()
                    && !matches!(state, "queued" | "starting" | "running" | "interrupted")
                {
                    view.undoable += batch.iter().filter(|change| !change.undone).count();
                }
                changes.extend(batch);
            }
            if !changes.is_empty() {
                view.detail.push_str(&format!("File changes ({}, {} can be undone):\n", changes.len(), view.undoable));
                for change in &changes {
                    let state = if change.undone {
                        " (undone)"
                    } else if change.checkpoint.deleted {
                        " (deleted)"
                    } else if change.checkpoint.existed {
                        ""
                    } else {
                        " (new file)"
                    };
                    view.detail.push_str(&format!("── {}{state}\n{}\n", change.checkpoint.path, change.diff));
                }
            }
            if let Ok(audit) = fs::read_to_string(attempt.join("tools.jsonl")) {
                let calls: Vec<String> = audit
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .map(|call| {
                        let mark = match asscode_mcp::checks::display_verdict(&call) {
                            "ok" => "✓",
                            "pending" | "started" | "running" | "stop requested" => "⏳",
                            "external" | "no stop sent" => "–",
                            _ => "✗",
                        };
                        format!("{mark} {} {} — {}", string(&call, "tool"), call["args"], string(&call, "detail"))
                    })
                    .collect();
                if !calls.is_empty() {
                    view.detail.push_str(&format!("Tool calls ({}):\n{}\n\n", calls.len(), calls.join("\n")));
                }
            }
            if let Some(text) = asscode_providers::live_text(&attempt)
                && !text.is_empty()
            {
                if asscode_providers::pretend_tool_calls(&text) {
                    view.detail.push_str(
                        "⚠ This answer imitates tool calls (lines like <invoke name=\"Bash\">). The model had no tools, so it \
did not look at anything: every \"I found\" or \"in the repo\" statement below is made up. Use only what follows from \
the brief itself, or request a revision.\n\n",
                    );
                }
                view.detail.push_str(&text);
                view.detail.push_str("\n\n");
                return self.task_activity(&queue, task, view);
            }
        }
        for receipt in queue.receipts(&task.key)? {
            view.detail.push_str(&format!(
                "Step {}: {}\n",
                receipt["step"].as_u64().unwrap_or(0) + 1,
                receipt["outcome"].as_str().unwrap_or("unknown")
            ));
            if let Some(path) = receipt["artifact"].as_str()
                && let Ok(text) = self.worker_artifact(path)
            {
                view.detail.push_str(&format!("{text}\n"));
            }
        }
        self.task_activity(&queue, task, view)
    }

    fn task_activity(&self, queue: &Queue, task: &Task, view: &mut View) -> Result<()> {
        let events = queue.recent_task_events(&task.key)?;
        if !events.is_empty() {
            view.detail.push_str("\nRecent activity\n");
            for event in events {
                view.detail.push_str(&format!("• {} — {}\n", display_state(&event.state), event.reason));
            }
        }
        Ok(())
    }

    fn worker_artifact(&self, path: &str) -> Result<String> {
        let path = Path::new(path).canonicalize()?;
        ensure!(path.starts_with(self.store.join("attempts")), "invalid result path");
        let mut value = String::new();
        File::open(path)?.take(64 * 1024).read_to_string(&mut value)?;
        Ok(value)
    }

    fn handoff_view(&self, view: &mut View) -> Result<()> {
        let briefs = self.briefs()?;
        view.auto_on = self.settings.auto_assign;
        view.auto_model = self.settings.auto_model.clone();
        view.auto_status = self.auto_line(&briefs);
        view.priority_folders = self.settings.priority_folders.clone().map(Option::unwrap_or_default);
        for brief in &briefs {
            let folder = Path::new(&view.priority_folders[brief.level]);
            let inside = brief.path.parent().and_then(|dir| dir.strip_prefix(folder).ok()).unwrap_or(Path::new(""));
            let level = automatic::LEVELS[brief.level];
            view.rows.push(Row {
                key: format!("file:{}", brief.path.display()),
                title: brief.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                subtitle: if inside.as_os_str().is_empty() {
                    format!("{level} priority")
                } else {
                    format!("{level} priority · {}/", inside.display())
                },
                state: brief.state(),
            });
        }
        if let Some(file) = self.selection.strip_prefix("file:").map(Path::new) {
            if let Some(root) = ledger_root(file)
                && let Ok(relative) = file.strip_prefix(&root)
                && let Some(page) = review_page(&root, &relative.to_string_lossy())
            {
                view.review_page = page.to_string_lossy().into_owned();
            }
            let mut text = String::new();
            if File::open(file).and_then(|f| f.take(256 * 1024).read_to_string(&mut text)).is_ok() {
                view.brief_text = text;
                view.brief_name = file.file_stem().and_then(|name| name.to_str()).unwrap_or_default().to_owned();
            }
        }
        if let Some((title, detail)) = &self.transcript {
            view.title = title.clone();
            view.detail = detail.clone();
            return Ok(());
        }
        let Some(file) = self.selection.strip_prefix("file:").map(PathBuf::from) else {
            view.title = "Handoffs".into();
            view.detail = if view.priority_folders.iter().all(String::is_empty) {
                "Choose the folder for your high, normal or low priority briefs above. The briefs (.md files) in those \
                 folders are listed here, and Automatic self assign works through the same list: high first, then \
                 normal, then low."
                    .into()
            } else if view.rows.is_empty() {
                "There are no briefs (.md files) in the folders you chose.".into()
            } else {
                "Select a brief to read it.".into()
            };
            return Ok(());
        };
        view.title = file.file_stem().and_then(|name| name.to_str()).unwrap_or_default().to_owned();
        let mut text = String::new();
        File::open(&file).context("cannot open the brief")?.take(256 * 1024).read_to_string(&mut text)?;
        match self.registered(&file) {
            Some((key, _, status)) => {
                view.subtitle = format!("{} · {}", display_state(&status), file.display());
                if let Some(sessions) = optional_store(|| sessions::Store::open(&self.store, false))? {
                    for checkpoint in serde_json::to_value(sessions.list(&key)?)?.as_array().into_iter().flatten() {
                        let id = checkpoint["checkpoint_id"].as_i64().unwrap_or_default().to_string();
                        let label = format!(
                            "Checkpoint {id} · {} messages",
                            checkpoint["message_count"].as_i64().unwrap_or_default()
                        );
                        view.checkpoints.push((id, label));
                    }
                }
                view.handoff_key = key;
            }
            None => view.subtitle = file.display().to_string(),
        }
        view.detail = text;
        Ok(())
    }

    fn approval_view(&self, view: &mut View) -> Result<()> {
        view.title = "Exact command".into();
        view.detail = "Select a request to see the executable and its arguments.".into();
        // Rule changes a model proposed come first: they wait for the owner like a command does.
        for proposal in asscode_mcp::rule_changes::pending(&self.store) {
            let key = format!("rule:{}", proposal.id);
            if key == self.selection {
                view.can_decide = true;
                view.title = "Proposed rule change".into();
                view.subtitle =
                    format!("{} · proposed by a model · Allow applies it, Deny drops it", proposal.path.display());
                view.detail = proposal.diff.clone();
            }
            view.rows.push(Row {
                key,
                title: format!("Rule change: {}", proposal.shown),
                subtitle: "Proposed by a model".into(),
                state: "waiting for you".into(),
            });
        }
        let Some(store) = optional_store(|| Approvals::open(&self.store, false))? else {
            return Ok(());
        };
        for approval in store.list()? {
            let key = approval.id.to_string();
            if key == self.selection {
                view.can_decide = approval.state == "pending";
                view.subtitle = format!("Request #{} · {}", key, display_state(&approval.state));
                view.detail = pretty(&serde_json::from_str::<Value>(&approval.exact_command)?)?;
            }
            view.rows.push(Row {
                key,
                title: approval.name,
                subtitle: format!("Request #{}", approval.id),
                state: display_state(&approval.state),
            });
        }
        Ok(())
    }
}

/// The owner's handoff folder when it exists: `~/Documents/to-do tasks` with a ledger.
fn default_handoff_root() -> Option<String> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let documents = glib_documents().unwrap_or_else(|| home.join("Documents"));
    let root = documents.join("to-do tasks");
    root.join(".handoffs/ledger.json").is_file().then(|| root.to_string_lossy().into_owned())
}

fn glib_documents() -> Option<PathBuf> {
    gtk::glib::user_special_dir(gtk::glib::UserDirectory::Documents)
}

/// The prompt for a queued brief: do the work it describes (the default), or only plan it.
pub(crate) fn brief_prompt(text: &str, plan_only: bool) -> String {
    let instruction = if plan_only {
        "Read the handoff brief below and write a concrete plan for doing it: the steps in order, the files and systems \
         involved, risks and open questions, and how each part will be verified. This is planning only: do not change \
         anything and do not claim anything has been done."
    } else {
        "Do the work in the handoff brief below, using your tools: make the changes, run the checks it asks for and \
         show their results. When you finish, say plainly what is done, what you verified and how, and what is not \
         done or still needs the owner (for example a step that needs an action only the owner can take)."
    };
    format!("{instruction}\n\n---\n\n{text}")
}

fn can_steer(task: &Task, attempt: &Path) -> bool {
    task.state == "running"
        && !task.cancel_requested
        && !attempt.join("input-closed").exists()
        && fs::read_to_string(attempt.join("step")).ok().and_then(|s| s.parse().ok()) == Some(task.next_step)
}

fn task_status(task: &Task) -> String {
    let status = format!("{} · {}/{} steps", display_state(&task.state), task.next_step, task.step_count);
    match task.worker_pid {
        Some(pid) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64);
            format!("{status} · PID {pid} · {}s elapsed", (now - task.updated_at).max(0))
        }
        None => status,
    }
}

fn private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn optional_store<T>(open: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    match open() {
        Ok(store) => Ok(Some(store)),
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::NotFound) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn display_state(value: &str) -> String {
    value.replace('_', " ")
}

fn string(value: &Value, field: &str) -> String {
    value[field].as_str().unwrap_or_default().to_owned()
}

fn pretty(value: &Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

fn transcript(export: &Value) -> Result<String> {
    let mut conversation = String::new();
    let messages = export["messages"].as_array().context("checkpoint has no conversation messages")?;
    for message in messages {
        let kind = message["type"].as_str().unwrap_or("message");
        conversation.push_str(&format!("{}\n", kind.to_uppercase()));
        if let Some(text) = message["text"].as_str() {
            conversation.push_str(text);
        } else if let Some(parts) = message["content"].as_array() {
            for part in parts {
                if part["type"] == "reasoning" {
                    continue;
                }
                match part["text"].as_str() {
                    Some(text) => conversation.push_str(text),
                    None => conversation.push_str(&pretty(part)?),
                }
                conversation.push('\n');
            }
        } else {
            conversation.push_str(&pretty(message)?);
        }
        conversation.push_str("\n\n");
    }
    if conversation.is_empty() {
        conversation.push_str("This checkpoint contains no messages.");
    }
    Ok(conversation)
}

/// A job's saved plan (`plan.json`, from the job_status tool) as a checklist instead of raw JSON. `None` when the
/// file is not a plan; the raw text is shown then.
fn plan_checklist(text: &str) -> Option<String> {
    let steps: Vec<Value> = serde_json::from_str(text).ok()?;
    if steps.is_empty() {
        return None;
    }
    let mut done = 0;
    let mut lines = Vec::new();
    for step in &steps {
        let name = step["step"].as_str()?;
        let (mark, note) = match step["status"].as_str()? {
            "done" => {
                done += 1;
                ("✓", "")
            }
            "active" => ("▶", "  (in progress)"),
            "blocked" => ("✗", "  (blocked)"),
            _ => ("○", ""),
        };
        lines.push(format!("{mark} {name}{note}"));
    }
    Some(format!("{done} of {} steps done\n{}", steps.len(), lines.join("\n")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_plan_reads_as_a_checklist() {
        let plan = r#"[{"step":"Read the brief","status":"done"},{"step":"Build","status":"active"},
            {"step":"Live checks","status":"blocked"},{"step":"Review page","status":"pending"}]"#;
        assert_eq!(
            super::plan_checklist(plan).as_deref(),
            Some(
                "1 of 4 steps done\n✓ Read the brief\n▶ Build  (in progress)\n✗ Live checks  (blocked)\n○ Review page"
            )
        );
        assert_eq!(super::plan_checklist("[]"), None);
        assert_eq!(super::plan_checklist("not json"), None);
    }

    /// A supervisor that goes away without the owner's Stop (the previous window's, finishing its shutdown) is
    /// replaced; after the owner's Stop it stays stopped. Uses the real desktop binary (cargo build first).
    #[test]
    #[ignore = "starts real supervisor processes from target/debug/asscode-desktop"]
    fn the_supervisor_comes_back_unless_the_owner_stopped_it() {
        use super::*;
        let exe = std::env::current_exe()
            .unwrap()
            .ancestors()
            .map(|dir| dir.join("debug/asscode-desktop"))
            .find(|path| path.is_file())
            .expect("cargo build first");
        unsafe { std::env::set_var("ASSCODE_SUPERVISOR_EXE", &exe) };
        let dir = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let store = dir.path().join("store");
        let wait = |want: bool| {
            for _ in 0..100 {
                if supervisor::online(&store).unwrap_or(false) == want {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        };
        // Whatever happens below (a failed assertion included), no supervisor outlives the test.
        struct StopOnDrop(PathBuf);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                for _ in 0..50 {
                    if !supervisor::online(&self.0).unwrap_or(false) {
                        return;
                    }
                    let _ = supervisor::request_stop(&self.0);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
        let _cleanup = StopOnDrop(store.clone());
        // The previous window's supervisor is still running when this window opens.
        fs::create_dir_all(&store).unwrap();
        fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let mut old = Command::new(&exe)
            .arg("--supervise")
            .arg(&store)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(wait(true), "old supervisor online");
        let mut backend = Backend::open(store.clone()).unwrap();
        // Other tests in this process switch autostart off through the environment; this one needs it on.
        backend.autostart_enabled = true;
        assert_eq!(backend.autostart().unwrap(), None, "an online supervisor is not started twice");
        // ... and then finishes its shutdown.
        supervisor::request_stop(&store).unwrap();
        assert!(wait(false), "old supervisor gone");
        let _ = old.wait();
        assert!(backend.keep_running().unwrap().is_some(), "a new supervisor is started");
        assert!(wait(true), "new supervisor online");
        assert_eq!(backend.lifecycle_notice().unwrap().as_deref(), Some("Supervisor online."));
        assert!(!backend.starting);
        // The owner's Stop is respected.
        backend.apply(Action::Service(false)).unwrap();
        assert!(wait(false), "stopped");
        for _ in 0..50 {
            let _ = backend.lifecycle_notice();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(backend.keep_running().unwrap(), None, "not restarted after the owner's Stop");
        assert!(!supervisor::online(&store).unwrap());
    }

    use super::*;

    /// The title bar's progress bar: a chat waiting for its answer counts as work; a finished one does not.
    #[test]
    fn busy_counts_chat_answers_in_progress() {
        let sandbox = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let store = sandbox.path().join("store");
        let backend = Backend::open(store.clone()).unwrap();
        assert!(!backend.busy().any(), "nothing runs in a new store");
        let chat = asscode_core::chat::create(&store, asscode_providers::Provider::Ollama, None, None).unwrap();
        let running = store.join("chats").join(&chat.id).join("running");
        fs::write(&running, std::process::id().to_string()).unwrap();
        assert_eq!(backend.busy(), Busy { jobs: 0, chats: 1 });
        assert_eq!(backend.busy().describe(), "1 chat answer in progress");
        fs::remove_file(&running).unwrap();
        assert!(!backend.busy().any());
        assert_eq!(Busy { jobs: 2, chats: 1 }.describe(), "2 jobs and 1 chat answer in progress");
    }

    #[test]
    fn supervisor_starts_with_the_app_and_stops_when_idle() {
        let sandbox = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let store = sandbox.path().join("store");
        let mut backend = Backend::open(store.clone()).unwrap();
        backend.autostart_enabled = true;
        // The test binary has no --supervise mode; use the CLI's supervisor through the same lock protocol.
        let cli = env!("CARGO_MANIFEST_DIR").replace("asscode-app", "../target/debug/asscode");
        let cli = Path::new(&cli).canonicalize().expect("build the CLI first: cargo build");
        backend.service = Some(Command::new(cli).arg("serve").arg(&backend.store).spawn().unwrap());
        backend.starting = true;
        // Whatever happens below, never leave this supervisor behind.
        struct Reap(PathBuf);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = supervisor::request_stop(&self.0);
            }
        }
        let _reap = Reap(backend.store.clone());
        let start = std::time::Instant::now();
        while !supervisor::online(&store).unwrap() {
            assert!(start.elapsed().as_secs() < 10, "supervisor did not come online");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Already online: autostart does nothing.
        assert!(backend.autostart().unwrap().is_none());
        assert_eq!(backend.apply(Action::Shutdown).unwrap(), "Supervisor stopping.");
        let status = backend.service.take().unwrap().wait().unwrap();
        assert!(status.success());
        assert!(!supervisor::online(&store).unwrap());
    }

    #[test]
    fn idle_task_view_offers_resume() {
        let sandbox = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let store = sandbox.path().join("store");
        let mut backend = Backend::open(store.clone()).unwrap();
        backend.providers = vec![asscode_providers::Status {
            provider: "claude".into(),
            label: "Claude".into(),
            available: true,
            models: vec!["default".into()],
            ..Default::default()
        }];
        backend
            .apply(Action::Local {
                title: "Idle fixture".into(),
                prompt: "fixture".into(),
                provider: "claude".into(),
                model: "default".into(),
                priority: 1,
                repository: None,
                reviewer: None,
                brief: None,
                use_tools: false,
            })
            .unwrap();
        let mut queue = Queue::open(&store, true).unwrap();
        let claim = queue.claim(false).unwrap().unwrap();
        let dir = store.join("attempts").join(claim.attempt.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("task"), &claim.key).unwrap();
        let reason = "Paused after 15 min without detected activity.";
        fs::write(dir.join("reason.txt"), reason).unwrap();
        queue.finish_with(&claim.key, asscode_core::queue::Outcome::Idle, None, Some(reason)).unwrap();
        backend.navigate(PAGE_REVIEW);
        backend.select(claim.key.clone());
        let view = backend.view().unwrap();
        assert!(view.can_resume && !view.can_review);
        assert!(view.detail.contains(reason) && !view.detail.contains("Stopped: Paused"));
        backend
            .apply(Action::TaskDecision { key: claim.key, decision: "resume".into(), reason: "manual retry".into() })
            .unwrap();
        assert_eq!(queue.list(true).unwrap()[0].state, "queued");
    }

    #[test]
    fn task_view_shows_diffs_and_undo_restores_files() {
        let sandbox = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let ws = sandbox.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("keep.txt"), "original line\n").unwrap();
        let policy = sandbox.path().join("policy.toml");
        fs::write(
            &policy,
            format!("version = 1\nworkspace = {:?}\nprotected = []\n[commands]\n", ws.display().to_string()),
        )
        .unwrap();
        let store = sandbox.path().join("store");
        let mut backend = Backend::open(store.clone()).unwrap();
        // A finished provider task whose model replaced keep.txt and created new.txt.
        backend.providers = vec![asscode_providers::Status {
            provider: "claude".into(),
            label: "Claude".into(),
            available: true,
            models: vec!["default".into()],
            ..Default::default()
        }];
        backend
            .apply(Action::Local {
                title: "t".into(),
                prompt: "p".into(),
                provider: "claude".into(),
                model: "default".into(),
                priority: 1,
                repository: None,
                reviewer: None,
                brief: None,
                use_tools: false,
            })
            .unwrap();
        let key = backend.selection.clone();
        backend.navigate(PAGE_USAGE);
        let usage = backend.view().unwrap();
        assert!(usage.detail.contains("Claude") && usage.detail.contains("OpenAI"));
        backend.select(key.clone());
        let attempt = backend.store.join("attempts/1");
        fs::create_dir_all(&attempt).unwrap();
        fs::write(attempt.join("task"), &key).unwrap();
        let job = asscode_mcp::JobConfig {
            local: false,
            policy: policy.clone(),
            store: backend.store.clone(),
            audit: attempt.join("tools.jsonl"),
            tools: vec![],
            record: None,
        };
        fs::write(attempt.join("mcp-job.json"), serde_json::to_vec(&job).unwrap()).unwrap();
        let undo = asscode_mcp::undo_dir(&attempt.join("tools.jsonl"));
        asscode_mcp::changes::record(
            &undo,
            Path::new("keep.txt"),
            Some((b"original line\n", 0o644)),
            b"changed line\n",
        )
        .unwrap();
        fs::write(ws.join("keep.txt"), "changed line\n").unwrap();
        asscode_mcp::changes::record(&undo, Path::new("new.txt"), None, b"brand new\n").unwrap();
        fs::write(ws.join("new.txt"), "brand new\n").unwrap();
        backend.page = PAGE_QUEUE;
        let view = backend.view().unwrap();
        assert_eq!(view.undoable, 0, "a queued job could start while undo is in progress");
        assert!(view.detail.contains("-original line") && view.detail.contains("+changed line"));
        assert!(view.detail.contains("new.txt (new file)") && view.detail.contains("+brand new"));
        fs::write(attempt.join("plan.json"), r#"[{"step":"Build","status":"active"}]"#).unwrap();
        let mut queue = Queue::open(&store, true).unwrap();
        queue.claim(false).unwrap().unwrap();
        queue.finish(&key, asscode_core::queue::Outcome::Complete, None).unwrap();
        backend.page = PAGE_REVIEW;
        fs::write(attempt.join("review.txt"), "Advisory note from reviewer").unwrap();
        let view = backend.view().unwrap();
        assert!(view.detail.contains("Advisory note from reviewer") && view.can_review);
        assert_eq!(view.undoable, 2);
        assert!(view.detail.contains("without a verified passing check") && view.detail.contains("Build"));
        let receipt =
            json!({"status":"done", "passing_check":true, "check_detail":"cargo test exited successfully (0)."});
        fs::write(attempt.join("contract.json"), receipt.to_string()).unwrap();
        let checked = backend.view().unwrap();
        assert!(checked.detail.starts_with("✓ cargo test") && checked.can_review);
        let evidence = || fs::read_to_string(asscode_core::evidence::task_page(&store, &key).unwrap()).unwrap();
        assert!(evidence().contains("✓ cargo test exited successfully (0)."));
        // Undo puts both back; a second undo has nothing left.
        let message = backend.apply(Action::Undo { key: key.clone() }).unwrap();
        assert!(message.contains("1 file(s) restored") && message.contains("1 created file(s) removed"), "{message}");
        assert_eq!(fs::read_to_string(ws.join("keep.txt")).unwrap(), "original line\n");
        assert!(!ws.join("new.txt").exists());
        assert_eq!(backend.view().unwrap().undoable, 0);
        assert!(backend.view().unwrap().detail.contains("Undo changed the files"));
        assert!(evidence().contains("Undo changed the files"));
        assert!(backend.apply(Action::Undo { key }).is_err());
    }

    #[test]
    fn handoffs_page_lists_the_assigned_folders() {
        let sandbox = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let root = sandbox.path().join("briefs");
        fs::create_dir_all(root.join(".handoffs")).unwrap();
        fs::create_dir_all(root.join("normal")).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(
            root.join(".handoffs/ledger.json"),
            r#"{"version":1,"entries":[{"file":"normal/Brief.md","title":"Brief","status":"open","archived":null}]}"#,
        )
        .unwrap();
        fs::write(root.join("normal/Brief.md"), "# Brief\nregistered text").unwrap();
        fs::write(root.join("tests/Provider test.md"), "# Provider test\nnot in the ledger").unwrap();
        let store = sandbox.path().join("store");
        let mut backend = Backend::open(store.clone()).unwrap();
        backend.page = 1;
        let assign = |backend: &mut Backend, level: usize, folder: &str| {
            let folder = Some(root.join(folder).display().to_string());
            backend.apply(Action::PriorityFolder { level, folder }).unwrap();
        };
        // Only the low priority folder: only its own files are listed, registered or not.
        assign(&mut backend, 2, "tests");
        let view = backend.view().unwrap();
        let titles: Vec<_> = view.rows.iter().map(|row| (row.title.as_str(), row.state.as_str())).collect();
        assert_eq!(titles, [("Provider test", "ready")]);
        backend.select(view.rows[0].key.clone());
        let view = backend.view().unwrap();
        assert!(view.detail.contains("not in the ledger"));
        assert!(view.handoff_key.is_empty());
        // With normal/ as well: the registered brief comes first, with its status, contents and checkpoints.
        assign(&mut backend, 1, "normal");
        let view = backend.view().unwrap();
        assert_eq!(view.rows.len(), 2);
        assert_eq!(view.rows[0].subtitle, "Normal priority");
        let brief = view.rows.iter().find(|row| row.title == "Brief").unwrap();
        assert_eq!(brief.state, "ready");
        backend.select(brief.key.clone());
        let view = backend.view().unwrap();
        assert!(view.detail.contains("registered text"));
        let key = view.handoff_key.clone();
        assert!(!key.is_empty());
        let view = backend.view().unwrap();
        let export = sandbox.path().join("export.json");
        fs::write(&export, r#"{"info":{"id":"ses_x","title":"T"},"messages":[{"id":"m1","type":"user","text":"hi"}]}"#)
            .unwrap();
        backend.apply(Action::Capture { key, path: export.display().to_string() }).unwrap();
        backend.transcript = None;
        assert_eq!(backend.view().unwrap().checkpoints.len(), 1);
        // A job made from the registered brief is linked to its handoff and appears as active work.
        backend.providers = vec![asscode_providers::Status {
            provider: "ollama".into(),
            label: "Ollama".into(),
            available: true,
            models: vec!["tiny".into()],
            ..Default::default()
        }];
        let brief_path = root.join("normal/Brief.md").display().to_string();
        backend
            .apply(Action::Local {
                title: "Brief".into(),
                prompt: "plan it".into(),
                provider: "ollama".into(),
                model: "tiny".into(),
                priority: 1,
                repository: None,
                reviewer: None,
                brief: Some(brief_path),
                use_tools: false,
            })
            .unwrap();
        let task_key = backend.selection.clone();
        let task =
            Queue::open(&store, false).unwrap().list(false).unwrap().into_iter().find(|t| t.key == task_key).unwrap();
        assert_eq!(task.handoff_key.as_deref(), Some(view.handoff_key.as_str()));
        backend.navigate(PAGE_QUEUE);
        assert_eq!(backend.view().unwrap().rows.len(), 1);
        backend.navigate(PAGE_REVIEW);
        assert!(backend.view().unwrap().rows.is_empty());
        // Cancelled work leaves the Work queue for History.
        Queue::open(&store, true).unwrap().change(&task_key, "cancel", "test").unwrap();
        backend.navigate(PAGE_QUEUE);
        assert!(backend.view().unwrap().rows.is_empty());
        backend.navigate(PAGE_HISTORY);
        assert_eq!(backend.view().unwrap().rows.len(), 1);
        // The folders are remembered for the next window.
        let again = Backend::open(store).unwrap();
        assert_eq!(again.settings.priority_folders[1].as_deref(), Some(root.join("normal").to_str().unwrap()));
    }
}
