use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const SCHEMA: &str = include_str!("queue.sql");

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub key: String,
    pub title: String,
    pub priority: Priority,
    pub handoff_key: Option<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "TaskKind::is_general")]
    pub kind: TaskKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gameplay: Option<GameplayReview>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    #[default]
    General,
    Gameplay,
}

impl TaskKind {
    fn is_general(&self) -> bool {
        matches!(self, Self::General)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplayReview {
    workspace: PathBuf,
    feature: String,
    production_map: String,
    actors: Vec<String>,
    runtime_checks: Vec<String>,
    regression_checks: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    High,
    Normal,
    Low,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Intern {
        model: String,
        category: String,
        prompt: PathBuf,
        schema: PathBuf,
        input: Option<PathBuf>,
        #[serde(default = "intern_timeout")]
        timeout_secs: u64,
    },
    Fixture {
        millis: u64,
        outcome: FixtureOutcome,
    },
    /// A model call through Claude (claude CLI, plan login), OpenAI (codex CLI, ChatGPT login) or Ollama.
    Provider {
        provider: asscode_providers::Provider,
        model: Option<String>,
        prompt: PathBuf,
        #[serde(default = "provider_timeout")]
        timeout_secs: u64,
        /// Operator policy whose workspace the model may work in through AssCode's MCP tools; None = no tools.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewer: Option<asscode_providers::Provider>,
    },
}

fn provider_timeout() -> u64 {
    900
}

impl Step {
    /// Stored step kind. Local model work ("intern", "local") runs one at a time.
    fn kind(&self) -> &'static str {
        match self {
            Step::Intern { .. } => "intern",
            Step::Fixture { .. } => "fixture",
            Step::Provider { provider: asscode_providers::Provider::Ollama, .. } => "local",
            Step::Provider { .. } => "provider",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixtureOutcome {
    Pass,
    Fail,
    Busy,
}

fn intern_timeout() -> u64 {
    300
}

#[derive(Debug, Serialize)]
pub struct Task {
    pub key: String,
    pub title: String,
    pub priority: i64,
    pub handoff_key: Option<String>,
    pub state: String,
    pub reason: String,
    pub next_step: usize,
    pub step_count: usize,
    pub worker_pid: Option<u32>,
    pub updated_at: i64,
    pub cancel_requested: bool,
    pub gameplay: bool,
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub sequence: i64,
    pub key: String,
    pub state: String,
    pub reason: String,
    pub step: usize,
    pub time: i64,
}

pub struct Claim {
    pub key: String,
    pub step_index: usize,
    pub step: Step,
    pub attempt: i64,
    pub feedback: Vec<String>,
}

pub struct Queue(Connection);

/// Reserved desktop key prefix. The automatic gate follows these jobs through queue waits and restarts.
pub const AUTO_HANDOFF: &str = "auto-handoff-";

impl Queue {
    pub fn open(directory: &Path, write: bool) -> Result<Self> {
        let mut sql = asscode_store::storage::database(directory, "queue.sqlite3", write)?;
        let version: i64 = sql.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 2 && write {
            let tx = sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            if version == 0 {
                tx.execute_batch(SCHEMA)?;
            } else if version == 1 {
                tx.execute_batch("ALTER TABLE task ADD COLUMN gameplay_report TEXT; PRAGMA user_version = 2;")?;
            } else {
                ensure!(version == 2, "unsupported queue database schema");
            }
            tx.commit()?;
        } else {
            ensure!(matches!(version, 1 | 2), "unsupported queue database schema");
        }
        Ok(Self(sql))
    }

    pub fn add(&mut self, spec: TaskSpec) -> Result<bool> {
        validate_label(&spec.key, 160)?;
        validate_label(&spec.title, 512)?;
        if let Some(handoff) = &spec.handoff_key {
            validate_label(handoff, 4096)?;
        }
        ensure!(
            matches!(spec.kind, TaskKind::Gameplay) == spec.gameplay.is_some(),
            "gameplay tasks require a gameplay contract; general tasks cannot declare one"
        );
        if let Some(gameplay) = &spec.gameplay {
            ensure!(gameplay.workspace.is_absolute(), "gameplay workspace must be absolute");
            validate_label(&gameplay.feature, 512)?;
            validate_label(&gameplay.production_map, 512)?;
            for names in [&gameplay.actors, &gameplay.runtime_checks, &gameplay.regression_checks] {
                ensure!(!names.is_empty() && names.len() <= 64, "gameplay contract requires named actors and checks");
                for name in names {
                    validate_label(name, 512)?;
                }
            }
        }
        ensure!((1..=32).contains(&spec.steps.len()), "a task requires 1 to 32 steps");
        for step in &spec.steps {
            match step {
                Step::Intern { model, category, prompt, schema, input, timeout_secs } => {
                    validate_label(model, 160)?;
                    validate_label(category, 160)?;
                    ensure!((1..=1800).contains(timeout_secs), "invalid intern timeout");
                    for path in [prompt, schema].into_iter().chain(input) {
                        ensure!(path.is_absolute(), "intern files require absolute paths");
                    }
                }
                Step::Fixture { millis, .. } => {
                    ensure!(*millis <= 120_000, "invalid fixture runtime");
                }
                Step::Provider { provider, model, prompt, timeout_secs, policy, repository, reviewer } => {
                    ensure!(reviewer.as_ref() != Some(provider), "review must use another provider");
                    ensure!(reviewer.is_none() || policy.is_some(), "diff review requires tools");
                    if let Some(repo) = repository {
                        ensure!(
                            repo.is_absolute() && policy.is_some() && spec.steps.len() == 1,
                            "isolation requires one tool job and an absolute Git root"
                        );
                    }
                    if let Some(policy) = policy {
                        ensure!(policy.is_absolute(), "a tool policy requires an absolute path");
                    }
                    if let Some(model) = model {
                        validate_label(model, 160)?;
                    }
                    ensure!((1..=3600).contains(timeout_secs), "invalid provider timeout");
                    ensure!(prompt.is_absolute(), "provider prompts require absolute paths");
                }
            }
        }
        ensure!(spec.resources.len() <= 16 && spec.after.len() <= 64, "too many task constraints");
        for names in [&spec.resources, &spec.after] {
            let mut seen = HashSet::new();
            for name in names {
                validate_label(name, 160)?;
                ensure!(seen.insert(name), "duplicate task constraint");
            }
        }

        let definition = serde_json::to_string(&spec)?;
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> =
            tx.query_row("SELECT definition FROM task WHERE key = ?1", [&spec.key], |row| row.get(0)).optional()?;
        if let Some(existing) = existing {
            ensure!(existing == definition, "task key already exists with a different definition");
            return Ok(false);
        }
        // Serialize selection with every other writer, even when two windows observed the same open brief.
        if spec.key.starts_with(AUTO_HANDOFF) {
            let key = spec.handoff_key.as_deref().context("an automatic job requires a handoff")?;
            let busy: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task WHERE handoff_key = ?1 OR
                  (handoff_key IS NOT NULL AND state IN ('queued','starting','running')))",
                [key],
                |row| row.get(0),
            )?;
            ensure!(!busy, "A handoff is already queued or this brief was previously assigned");
        }
        tx.execute(
            "INSERT INTO task (key, title, priority, handoff_key, step_count, definition)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![spec.key, spec.title, spec.priority as i64, spec.handoff_key, spec.steps.len() as i64, definition],
        )?;
        for dependency in &spec.after {
            ensure!(dependency != &spec.key, "a task cannot depend on itself");
            tx.execute(
                "INSERT INTO dependency (task_key, prerequisite) VALUES (?1, ?2)",
                params![spec.key, dependency],
            )
            .context("an earlier task is required for every dependency")?;
        }
        for resource in &spec.resources {
            tx.execute("INSERT INTO task_resource VALUES (?1, ?2)", params![spec.key, resource])?;
        }
        for (index, step) in spec.steps.iter().enumerate() {
            let kind = step.kind();
            tx.execute(
                "INSERT INTO step VALUES (?1, ?2, ?3, ?4)",
                params![spec.key, index as i64, kind, serde_json::to_string(step)?],
            )?;
        }
        record(&tx, &spec.key)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn list(&self, supervisor_online: bool) -> Result<Vec<Task>> {
        let mut query = self.0.prepare(
            "SELECT key, title, priority, handoff_key, state, reason, next_step, step_count,
                    worker_pid, updated_at, cancel_requested,
                    COALESCE(json_type(definition, '$.gameplay') = 'object', 0)
             FROM task ORDER BY priority, id",
        )?;
        let tasks = query.query_map([], |row| {
            let state: String = row.get(4)?;
            let interrupted = !supervisor_online && matches!(state.as_str(), "starting" | "running");
            Ok(Task {
                key: row.get(0)?,
                title: row.get(1)?,
                priority: row.get(2)?,
                handoff_key: row.get(3)?,
                state: if interrupted { "interrupted".into() } else { state },
                reason: if interrupted { "supervisor unavailable; outcome unknown".into() } else { row.get(5)? },
                next_step: row.get::<_, u32>(6)? as usize,
                step_count: row.get::<_, u32>(7)? as usize,
                worker_pid: if interrupted { None } else { row.get(8)? },
                updated_at: row.get(9)?,
                cancel_requested: row.get(10)?,
                gameplay: row.get(11)?,
            })
        })?;
        Ok(tasks.collect::<rusqlite::Result<_>>()?)
    }

    /// A task's definition as it was queued.
    pub fn spec(&self, key: &str) -> Result<TaskSpec> {
        let definition: String = self
            .0
            .query_row("SELECT definition FROM task WHERE key = ?1", [key], |row| row.get(0))
            .optional()?
            .context("no such task")?;
        Ok(serde_json::from_str(&definition)?)
    }

    pub fn events(&self, after: i64) -> Result<Vec<Event>> {
        let mut query = self.0.prepare(
            "SELECT sequence, task_key, state, reason, step_index, event_time
             FROM queue_event WHERE sequence > ?1 ORDER BY sequence LIMIT 200",
        )?;
        let rows = query.query_map([after], |row| {
            Ok(Event {
                sequence: row.get(0)?,
                key: row.get(1)?,
                state: row.get(2)?,
                reason: row.get(3)?,
                step: row.get::<_, u32>(4)? as usize,
                time: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn recent_task_events(&self, key: &str) -> Result<Vec<Event>> {
        let mut query = self.0.prepare(
            "SELECT sequence, task_key, state, reason, step_index, event_time
             FROM queue_event WHERE task_key = ?1 ORDER BY sequence DESC LIMIT 16",
        )?;
        let rows = query.query_map([key], |row| {
            Ok(Event {
                sequence: row.get(0)?,
                key: row.get(1)?,
                state: row.get(2)?,
                reason: row.get(3)?,
                step: row.get::<_, u32>(4)? as usize,
                time: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn claim(&mut self, fixtures: bool) -> Result<Option<Claim>> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let selected: Option<(String, u32, String)> = tx
            .query_row(
                "SELECT t.key, t.next_step, s.definition
             FROM task t JOIN step s ON s.task_key = t.key AND s.step_index = t.next_step
             WHERE t.state = 'queued'
               AND (s.kind != 'fixture' OR ?1)
               AND (t.handoff_key IS NULL OR NOT EXISTS (
                   SELECT 1 FROM task active WHERE active.handoff_key IS NOT NULL
                     AND active.state IN ('starting','running')))
               AND (s.kind NOT IN ('intern', 'local') OR NOT EXISTS (
                   SELECT 1 FROM task live JOIN step work
                     ON work.task_key = live.key AND work.step_index = live.next_step
                   WHERE live.state IN ('starting', 'running') AND work.kind IN ('intern', 'local')))
               AND NOT EXISTS (
                   SELECT 1 FROM dependency d JOIN task p ON p.key = d.prerequisite
                   WHERE d.task_key = t.key AND p.state NOT IN ('approved', 'archived'))
               AND NOT EXISTS (
                   SELECT 1 FROM task_resource wanted JOIN task_resource held USING (resource)
                     JOIN task live ON live.key = held.task_key
                   WHERE wanted.task_key = t.key AND live.state IN ('starting', 'running'))
             ORDER BY t.priority, t.id LIMIT 1",
                [fixtures],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((key, step_index, definition)) = selected else {
            return Ok(None);
        };
        let step = serde_json::from_str(&definition).context("invalid stored step")?;
        // Read the review history in the same transaction as admission. A retry of
        // the revision must not lose the owner's correction to the original task.
        let mut feedback = tx
            .prepare(
                "SELECT reason FROM queue_event WHERE task_key=?1 AND state='needs_revision'
             AND step_index=?2+1 ORDER BY sequence DESC LIMIT 4",
            )?
            .query_map(params![key, step_index], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        feedback.reverse();
        tx.execute(
            "UPDATE task SET state = 'starting', reason = 'step admitted', updated_at = unixepoch()
             WHERE key = ?1",
            [&key],
        )?;
        record(&tx, &key)?;
        let attempt = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(Claim { key, step_index: step_index as usize, step, attempt, feedback }))
    }

    pub fn started(&mut self, key: &str, pid: u32) -> Result<()> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "UPDATE task SET state = 'running', reason = 'worker started', worker_pid = ?2,
                        updated_at = unixepoch() WHERE key = ?1 AND state = 'starting'",
                params![key, pid],
            )? == 1,
            "task was not in starting state"
        );
        record(&tx, key)?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish(&mut self, key: &str, result: Outcome, artifact: Option<&str>) -> Result<()> {
        self.finish_with(key, result, artifact, None)
    }

    /// Like `finish`, with the worker's own account of why a step did not succeed (its `reason.txt`). That account
    /// becomes the task's reason; the fixed wording below is only the fallback. Without it every blocked step read
    /// "shared worker guard refused admission", even when the model itself reported the blocker.
    pub fn finish_with(
        &mut self,
        key: &str,
        result: Outcome,
        artifact: Option<&str>,
        detail: Option<&str>,
    ) -> Result<()> {
        let detail = detail.map(one_line).filter(|line| !line.is_empty());
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (index, total, cancelled, gameplay): (i64, i64, bool, bool) = tx
            .query_row(
                "SELECT next_step, step_count, cancel_requested,
                        COALESCE(json_type(definition, '$.gameplay') = 'object', 0) FROM task
             WHERE key = ?1 AND state IN ('starting', 'running')",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .context("no active claim for task")?;
        let (state, reason, advanced) = match (cancelled, result) {
            (true, _) => ("cancelled", "worker stopped or finished after cancellation request", false),
            (_, Outcome::Complete) if index + 1 == total && gameplay => {
                ("blocked", "waiting for six independent gameplay receipts", true)
            }
            (_, Outcome::Complete) if index + 1 == total => ("waiting_review", "all steps reported success", true),
            (_, Outcome::Complete) => ("queued", "step succeeded; next step ready", true),
            (_, Outcome::Blocked) => ("blocked", "shared worker guard refused admission", false),
            (_, Outcome::Failed) => ("failed", "worker did not produce a valid successful result", false),
            (_, Outcome::TimedOut) => ("failed", "time limit reached", false),
            (_, Outcome::Idle) => ("paused", "No activity detected. Resume retries this step.", false),
            (_, Outcome::Stopped) => ("paused", OWNER_STOPPED, false),
        };
        let reason = match &detail {
            Some(detail) if !cancelled && !advanced => detail.as_str(),
            _ => reason,
        };
        tx.execute(
            "INSERT INTO step_receipt (task_key, step_index, outcome, artifact)
             VALUES (?1, ?2, ?3, ?4)",
            params![key, index, state, if advanced { artifact } else { None }],
        )?;
        tx.execute(
            "UPDATE task SET state = ?2, reason = ?3, worker_pid = NULL, cancel_requested = 0,
                   next_step = next_step + ?4, updated_at = unixepoch() WHERE key = ?1",
            params![key, state, reason, advanced],
        )?;
        record(&tx, key)?;
        tx.commit()?;
        Ok(())
    }

    pub fn receipts(&self, key: &str) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT step_index, outcome, artifact, event_time FROM step_receipt WHERE task_key = ?1 ORDER BY id",
        )?;
        let rows = query.query_map([key], |row| {
            Ok(serde_json::json!({
                "step": row.get::<_, u32>(0)?,
                "outcome": row.get::<_, String>(1)?,
                "artifact": row.get::<_, Option<String>>(2)?,
                "time": row.get::<_, i64>(3)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn cancel_requested(&self, key: &str) -> Result<bool> {
        Ok(self.0.query_row("SELECT cancel_requested FROM task WHERE key = ?1", [key], |row| row.get(0))?)
    }

    pub fn gameplay_evidence(&mut self, key: &str, file: &Path) -> Result<Value> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let definition: String = tx
            .query_row(
                "SELECT definition FROM task WHERE key = ?1 AND state IN ('blocked', 'waiting_review')
             AND next_step = step_count",
                [key],
                |row| row.get(0),
            )
            .context("gameplay task must have finished its implementation steps")?;
        let task: TaskSpec = serde_json::from_str(&definition)?;
        let gameplay = task.gameplay.context("task has no gameplay contract")?;
        let file = file.canonicalize().context("cannot resolve gameplay report")?;
        let metrics = gameplay.verify(&file)?;
        let file = file.to_str().context("gameplay report path must be UTF-8")?;
        tx.execute(
            "UPDATE task SET state = 'waiting_review', reason = 'six gameplay gates verified',
                    gameplay_report = ?2, updated_at = unixepoch() WHERE key = ?1",
            params![key, file],
        )?;
        record(&tx, key)?;
        tx.commit()?;
        Ok(metrics)
    }

    pub fn change(&mut self, key: &str, action: &str, reason: &str) -> Result<()> {
        validate_label(reason, 2048)?;
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, finished, definition, report): (String, bool, String, Option<String>) = tx
            .query_row(
                "SELECT state, next_step = step_count, definition, gameplay_report
                        FROM task WHERE key = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .context("unknown task")?;
        // A completed job has no next step. Reopen just the final step and
        // invalidate the previous gameplay report. Keep all original receipts.
        if matches!((action, state.as_str()), ("revise", "waiting_review") | ("resume", "needs_revision")) {
            ensure!(finished, "cannot revise an unfinished step");
            if action == "revise" {
                tx.execute("UPDATE task SET state='needs_revision', reason=?2 WHERE key=?1", params![key, reason])?;
                record(&tx, key)?;
            }
            tx.execute(
                "UPDATE task SET state='queued',next_step=step_count-1,gameplay_report=NULL,
                        cancel_requested=0,updated_at=unixepoch() WHERE key=?1",
                [key],
            )?;
            record(&tx, key)?;
            tx.commit()?;
            return Ok(());
        }
        let (next, cancel_requested) = match (action, state.as_str()) {
            ("approve", "waiting_review") => {
                let task: TaskSpec = serde_json::from_str(&definition)?;
                if let Some(gameplay) = task.gameplay {
                    gameplay.verify(Path::new(report.as_deref().context("gameplay report missing")?))?;
                }
                ("approved", false)
            }
            ("archive", "approved") => ("archived", false),
            ("resume", "blocked" | "paused" | "failed") if !finished => ("queued", false),
            ("cancel", "starting" | "running") => (state.as_str(), true),
            ("cancel", "queued" | "blocked" | "paused" | "failed" | "waiting_review" | "needs_revision") => {
                ("cancelled", false)
            }
            _ => anyhow::bail!("invalid transition from {state} via {action}"),
        };
        tx.execute(
            "UPDATE task SET state = ?2, reason = ?3, cancel_requested = ?4, updated_at = unixepoch()
             WHERE key = ?1",
            params![key, next, reason, cancel_requested],
        )?;
        record(&tx, key)?;
        tx.commit()?;
        Ok(())
    }

    /// Tasks a supervisor was running when it was lost become paused. Returns their keys.
    pub fn recover(&mut self) -> Result<Vec<String>> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let keys = {
            let mut query = tx.prepare("SELECT key FROM task WHERE state IN ('starting', 'running')")?;
            query.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for key in &keys {
            tx.execute(
                "UPDATE task SET state = 'paused', worker_pid = NULL, cancel_requested = 0,
                        reason = 'previous supervisor lost; outcome unknown; confirm before retrying',
                        updated_at = unixepoch() WHERE key = ?1",
                [key],
            )?;
            record(&tx, key)?;
        }
        tx.commit()?;
        Ok(keys)
    }

    /// Paused tasks whose reason is exactly this one.
    pub fn paused_because(&self, reason: &str) -> Result<Vec<String>> {
        let mut query = self.0.prepare("SELECT key FROM task WHERE state = 'paused' AND reason = ?1 ORDER BY key")?;
        Ok(query.query_map([reason], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Give a paused task another reason (it stays paused).
    pub fn explain_pause(&mut self, key: &str, reason: &str) -> Result<()> {
        validate_label(reason, 2048)?;
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE task SET reason = ?2, updated_at = unixepoch() WHERE key = ?1 AND state = 'paused'",
            params![key, reason],
        )? == 1
        {
            record(&tx, key)?;
        }
        tx.commit()?;
        Ok(())
    }
}

impl GameplayReview {
    fn verify(self, report: &Path) -> Result<Value> {
        let workspace = self.workspace.canonicalize().context("cannot resolve gameplay workspace")?;
        let bundle = report.parent().context("no gameplay evidence directory")?;
        ensure!(!bundle.starts_with(&workspace), "gameplay receipts must live outside the model workspace");
        let git = |args: &[&str]| -> Result<Vec<u8>> {
            let output = Command::new("/usr/bin/git")
                .args(["-c", "core.fsmonitor=false"])
                .args(args)
                .current_dir(&workspace)
                .env_clear()
                .env("PATH", "/usr/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()?;
            ensure!(output.status.success(), "cannot verify the gameplay Git revision");
            Ok(output.stdout)
        };
        let top_level = git(&["rev-parse", "--show-toplevel"])?;
        ensure!(
            top_level.trim_ascii_end() == workspace.as_os_str().as_encoded_bytes(),
            "gameplay workspace must be the Git root"
        );
        ensure!(
            git(&["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
            "gameplay evidence requires a clean committed workspace"
        );
        let commit = git(&["rev-parse", "--verify", "HEAD"])?;
        let contract = asscode_policy::gameplay::Contract {
            feature: self.feature,
            workspace_revision: format!("{:x}", Sha256::digest(commit.trim_ascii_end())),
            production_map: self.production_map,
            actors: self.actors,
            runtime_checks: self.runtime_checks,
            regression_checks: self.regression_checks,
        };
        asscode_policy::verify(
            asscode_policy::EvidenceRule::GameplayGates(contract),
            OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(report)?,
            Some(bundle),
        )
    }
}

pub enum Outcome {
    Complete,
    Blocked,
    Failed,
    TimedOut,
    Idle,
    Stopped,
}

/// Reason of a step stopped with the supervisor on the owner's request: it waits for the owner.
pub const OWNER_STOPPED: &str = "supervisor stopped; confirm before retrying";
/// Reason of a step stopped because the supervisor was told to end by the system (logout, restart, an update):
/// the next supervisor continues it by itself.
pub const SESSION_ENDED: &str = "the session ended under this step; it continues by itself when AssCode is open again";

/// Longest worker reason kept as a task's reason, in characters.
const REASON_CHARS: usize = 500;

/// A worker's reason as one printable line for the queue: whitespace runs become one space, control characters go,
/// and a long text is cut with an ellipsis.
fn one_line(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(REASON_CHARS) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line,
    }
}

fn validate_label(value: &str, limit: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control),
        "invalid task label or reason"
    );
    Ok(())
}

fn record(tx: &Connection, key: &str) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO queue_event (task_key, state, reason, step_index)
         SELECT key, state, reason, next_step FROM task WHERE key = ?1",
        [key],
    )?;
    Ok(())
}

#[cfg(test)]
mod finish_tests {
    use super::*;

    fn queued(queue: &mut Queue, key: &str) {
        queue
            .add(TaskSpec {
                key: key.into(),
                title: "Brief".into(),
                priority: Priority::Normal,
                handoff_key: None,
                resources: vec![],
                after: vec![],
                steps: vec![Step::Fixture { millis: 1, outcome: FixtureOutcome::Busy }],
                kind: TaskKind::General,
                gameplay: None,
            })
            .unwrap();
        assert_eq!(queue.claim(true).unwrap().unwrap().key, key);
    }

    #[test]
    fn handoffs_share_one_slot_and_automatic_assignment_is_unique() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = dir.path().join("store");
        let mut queue = Queue::open(&store, true)?;
        let mut other = Queue::open(&store, true)?;
        let task = |key: &str, brief: Option<&str>| TaskSpec {
            key: key.into(),
            title: key.into(),
            priority: Priority::Normal,
            handoff_key: brief.map(str::to_owned),
            resources: vec![],
            after: vec![],
            steps: vec![Step::Fixture { millis: 1, outcome: FixtureOutcome::Pass }],
            kind: TaskKind::General,
            gameplay: None,
        };
        queue.add(task("first", Some("A")))?;
        assert!(other.add(task("auto-handoff-1", Some("B"))).is_err());
        queue.add(task("second", Some("B")))?;
        assert_eq!(queue.claim(true)?.unwrap().key, "first");
        assert!(other.claim(true)?.is_none());
        queue.started("first", 123)?;
        assert!(other.claim(true)?.is_none());
        other.add(task("independent", None))?;
        assert_eq!(other.claim(true)?.unwrap().key, "independent");
        queue.finish("first", Outcome::Complete, None)?;
        assert_eq!(other.claim(true)?.unwrap().key, "second");
        other.finish("second", Outcome::Idle, None)?;
        assert!(queue.add(task("auto-handoff-2", Some("B"))).is_err());
        queue.add(task("auto-handoff-3", Some("C")))?;
        assert!(other.add(task("auto-handoff-4", Some("D"))).is_err());
        Ok(())
    }

    #[test]
    fn revision_reruns_the_last_step_with_feedback_and_new_receipts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut queue = Queue::open(&dir.path().join("store"), true)?;
        queued(&mut queue, "rev");
        queue.finish("rev", Outcome::Complete, None)?;
        queue.change("rev", "revise", "Add the empty case")?;
        assert_eq!(queue.list(true)?[0].state, "queued");
        let next = queue.claim(true)?.unwrap();
        assert_eq!(next.feedback, ["Add the empty case"]);
        assert_eq!(next.step_index, 0);
        queue.finish("rev", Outcome::Idle, None)?;
        queue.change("rev", "resume", "keep going")?;
        assert_eq!(queue.claim(true)?.unwrap().feedback, next.feedback);
        queue.finish("rev", Outcome::Complete, None)?;
        assert_eq!(queue.receipts("rev")?.len(), 3);
        assert_eq!(queue.list(true)?[0].state, "waiting_review");
        Ok(())
    }

    #[test]
    fn retry_recovers_legacy_completed_revisions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut queue = Queue::open(&dir.path().join("store"), true)?;
        queued(&mut queue, "legacy");
        queue.finish("legacy", Outcome::Complete, None)?;
        queue
            .0
            .execute("UPDATE task SET state='needs_revision',reason='Keep the existing API' WHERE key='legacy'", [])?;
        record(&queue.0, "legacy")?;
        queue.change("legacy", "resume", "Retry step")?;
        assert_eq!(queue.claim(true)?.unwrap().feedback, ["Keep the existing API"]);
        Ok(())
    }

    #[test]
    fn idle_requires_manual_resume_without_advancing() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&dir.path().join("store"), true).unwrap();
        queued(&mut queue, "quiet");
        queue.finish_with("quiet", Outcome::Idle, None, Some("idle fixture")).unwrap();
        assert!(queue.claim(true).unwrap().is_none());
        let task = queue.list(true).unwrap().remove(0);
        assert_eq!((task.state.as_str(), task.next_step, task.reason.as_str()), ("paused", 0, "idle fixture"));
        assert_eq!(queue.receipts("quiet").unwrap()[0]["outcome"], "paused");
        queue.change("quiet", "resume", "owner retry").unwrap();
        assert_eq!(queue.claim(true).unwrap().unwrap().step_index, 0);
        queue.finish("quiet", Outcome::TimedOut, None).unwrap();
        assert_eq!(queue.list(true).unwrap()[0].state, "failed");
    }

    fn reason(queue: &Queue, key: &str) -> String {
        queue.list(true).unwrap().into_iter().find(|task| task.key == key).unwrap().reason
    }

    /// A blocked step says why the worker stopped (here: the model's own blocker), not a fixed guard message.
    #[test]
    fn a_blocked_step_keeps_the_workers_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&dir.path().join("store"), true).unwrap();
        queued(&mut queue, "handoff");
        let why = "the model reported it is blocked: 0/10 live checks.\n  Owner-only Unreal\tstartup.";
        queue.finish_with("handoff", Outcome::Blocked, None, Some(why)).unwrap();
        assert_eq!(
            reason(&queue, "handoff"),
            "the model reported it is blocked: 0/10 live checks. Owner-only Unreal startup."
        );
        let last = queue.recent_task_events("handoff").unwrap().remove(0);
        assert_eq!((last.state.as_str(), last.reason.as_str()), ("blocked", reason(&queue, "handoff").as_str()));
    }

    /// Without a reason from the worker (the shared local-model guard's exit 3) the old wording remains.
    #[test]
    fn without_a_worker_reason_the_guard_wording_remains() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&dir.path().join("store"), true).unwrap();
        queued(&mut queue, "intern");
        queue.finish("intern", Outcome::Blocked, None).unwrap();
        assert_eq!(reason(&queue, "intern"), "shared worker guard refused admission");
        queued(&mut queue, "blank");
        queue.finish_with("blank", Outcome::Blocked, None, Some(" \n ")).unwrap();
        assert_eq!(reason(&queue, "blank"), "shared worker guard refused admission");
    }

    /// A long reason is cut to one readable line; control characters never reach the window.
    #[test]
    fn a_long_reason_is_cut_and_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&dir.path().join("store"), true).unwrap();
        queued(&mut queue, "long");
        let why = format!("\u{1b}[31m{}", "é".repeat(2000));
        queue.finish_with("long", Outcome::Failed, None, Some(&why)).unwrap();
        let stored = reason(&queue, "long");
        assert!(!stored.chars().any(char::is_control), "{stored:?}");
        assert!(stored.ends_with('…') && stored.chars().count() <= REASON_CHARS + 1, "{}", stored.chars().count());
    }

    /// Cancellation keeps its own wording even when the worker left a reason.
    #[test]
    fn a_cancelled_step_keeps_the_cancel_wording() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(&dir.path().join("store"), true).unwrap();
        queued(&mut queue, "cancel");
        queue.change("cancel", "cancel", "owner").unwrap();
        queue.finish_with("cancel", Outcome::Blocked, None, Some("Usage guard stopped job")).unwrap();
        assert_eq!(reason(&queue, "cancel"), "worker stopped or finished after cancellation request");
    }
}
