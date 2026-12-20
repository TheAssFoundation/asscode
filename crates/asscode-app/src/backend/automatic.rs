//! The owner's priority folders, and "Automatic self assign", which works through them.
//!
//! The owner gives AssCode a folder for high, normal and low priority briefs. `briefs` lists what is in them: the
//! Handoffs page shows that list and automatic assignment takes from the same one, so nothing can be picked up that is
//! not on the page. What the owner puts in those folders is the work: a brief needs no registration, and what a handoff
//! ledger says about it never holds it back. A ledger, when there is one, only lends its titles and is never written.
use super::*;
use asscode_providers::{Provider, admission};
use std::{collections::HashMap, os::unix::fs::OpenOptionsExt};

pub const LEVELS: [&str; 3] = ["High", "Normal", "Low"];
/// Briefs listed, at most, and how deep below an assigned folder they may be.
const BRIEFS: usize = 2000;
const DEPTH: usize = 4;

pub(super) struct Brief {
    pub path: PathBuf,
    /// Index into `LEVELS`.
    pub level: usize,
    /// What its jobs are linked to: the ledger's key, or the file itself when no ledger knows it.
    pub key: String,
    pub title: String,
    /// What a ledger says about it, shown for information only.
    status: Option<String>,
    /// The state of the newest job made from it.
    pub job: Option<String>,
}

impl Brief {
    /// Every brief in an assigned folder is work to do, until it has been given to a job.
    fn ready(&self) -> bool {
        self.job.is_none()
    }

    pub fn state(&self) -> String {
        match (&self.job, &self.status) {
            (Some(job), _) => format!("job {}", display_state(job)),
            (None, Some(status)) if status != "open" => format!("ready (ledger: {})", display_state(status)),
            (None, _) => "ready".into(),
        }
    }
}

/// What jobs made from a file are linked to when no ledger knows it.
pub(super) fn file_key(path: &Path) -> String {
    format!("file:{}", path.display())
}

impl Backend {
    pub(super) fn assign_folder(&mut self, level: usize, folder: Option<String>) -> Result<String> {
        let name = LEVELS.get(level).context("unknown priority")?;
        self.selection.clear();
        self.transcript = None;
        let Some(folder) = folder else {
            self.settings.priority_folders[level] = None;
            self.save_settings()?;
            return Ok(format!("No {} priority folder any more. Its files are untouched.", name.to_lowercase()));
        };
        let folder = Path::new(&folder).canonicalize().context("cannot open that folder")?;
        ensure!(folder.is_dir(), "choose a folder");
        ensure!(
            folder != Path::new("/")
                && std::env::var_os("HOME").is_none_or(|home| !Path::new(&home).starts_with(&folder)),
            "choose the folder your briefs are in, not your whole home folder"
        );
        let shown = folder.to_str().context("the folder's name is not valid text")?.to_owned();
        if let Some(other) = (0..LEVELS.len())
            .find(|other| *other != level && self.settings.priority_folders[*other].as_ref() == Some(&shown))
        {
            bail!(
                "That is already your {} priority folder. Choose another, or clear that one first.",
                LEVELS[other].to_lowercase()
            );
        }
        if let Some(root) = ledger_root(&folder) {
            // A ledger that cannot be read costs its titles, not the folder.
            let _ = Handoffs::open(&self.store, true).and_then(|mut store| store.import(&root));
            let root = root.to_string_lossy().into_owned();
            if !self.settings.handoff_roots.contains(&root) {
                self.settings.handoff_roots.push(root);
            }
        }
        self.settings.priority_folders[level] = Some(shown.clone());
        self.save_settings()?;
        Ok(format!("{name} priority briefs come from {shown}."))
    }

    /// The briefs in the assigned folders: high before normal before low, each in name order. A file in two assigned
    /// folders (one inside the other) counts for the inner one.
    pub(super) fn briefs(&self) -> Result<Vec<Brief>> {
        let folders: Vec<(usize, PathBuf)> = self
            .settings
            .priority_folders
            .iter()
            .enumerate()
            .filter_map(|(level, folder)| Some((level, PathBuf::from(folder.as_ref()?))))
            .collect();
        if folders.is_empty() {
            return Ok(vec![]);
        }
        let mut ledger: HashMap<PathBuf, Value> = HashMap::new();
        if let Some(store) = optional_store(|| Handoffs::open(&self.store, false))? {
            for entry in serde_json::to_value(store.list()?)?.as_array().into_iter().flatten() {
                // Also entries the ledger has dropped since: jobs made from them are still found by their key.
                ledger.insert(Path::new(&string(entry, "source_root")).join(string(entry, "file")), entry.clone());
            }
        }
        // Newest job last, so it is the one that stays.
        let mut tasks = match optional_store(|| Queue::open(&self.store, false))? {
            Some(queue) => queue.list(true)?,
            None => vec![],
        };
        tasks.sort_by_key(|task| task.updated_at);
        let jobs: HashMap<String, String> =
            tasks.into_iter().filter_map(|task| Some((task.handoff_key?, task.state))).collect();
        let mut briefs = Vec::new();
        for (level, folder) in &folders {
            let mut pending = vec![(folder.clone(), 0)];
            while let Some((dir, depth)) = pending.pop() {
                for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let (path, name) = (entry.path(), entry.file_name());
                    let (Some(name), Ok(kind)) = (name.to_str(), entry.file_type()) else { continue };
                    if name.starts_with('.') {
                        continue;
                    }
                    if kind.is_dir() {
                        if depth < DEPTH && !folders.iter().any(|(_, other)| *other == path) {
                            pending.push((path, depth + 1));
                        }
                        continue;
                    }
                    // Notes about a folder are not work to do.
                    let notes = ["README.md", "SESSION.md", "FILETREE.md"].iter().any(|n| name.eq_ignore_ascii_case(n));
                    if !kind.is_file() || !name.ends_with(".md") || notes || briefs.len() >= BRIEFS {
                        continue;
                    }
                    let entry = ledger.get(&path);
                    let key = entry.map_or_else(|| file_key(&path), |entry| string(entry, "key"));
                    // Also the jobs from before a ledger knew the file.
                    let job = jobs.get(&key).or_else(|| jobs.get(&file_key(&path))).cloned();
                    briefs.push(Brief {
                        level: *level,
                        title: entry
                            .map(|entry| string(entry, "title"))
                            .filter(|title| !title.trim().is_empty())
                            .unwrap_or_else(|| name.trim_end_matches(".md").to_owned()),
                        status: entry.map(|entry| string(entry, "status")),
                        job,
                        path,
                        key,
                    });
                }
            }
        }
        briefs.sort_by(|a, b| (a.level, &a.path).cmp(&(b.level, &b.path)));
        Ok(briefs)
    }

    /// The switch itself: always takes effect and is remembered. What is still missing is said in the status.
    pub(super) fn set_auto(&mut self, on: bool) -> Result<String> {
        self.settings.auto_assign = on;
        self.auto_status.clear();
        self.save_settings()?;
        Ok(if on {
            "Automatic self assign is on.".into()
        } else {
            "Automatic self assign is off. A job that already started keeps running.".into()
        })
    }

    /// One line under the switch.
    pub(super) fn auto_line(&self, briefs: &[Brief]) -> String {
        if self.settings.auto_assign {
            return if self.auto_status.is_empty() {
                "On. Looking for work…".into()
            } else {
                self.auto_status.clone()
            };
        }
        let ready = |level| briefs.iter().filter(|brief| brief.level == level && brief.ready()).count();
        format!("Off. Ready to start: {} high, {} normal, {} low.", ready(0), ready(1), ready(2))
    }

    /// The owner's choice of model for automatic work; None lets AssCode take the plan with the most left.
    pub(super) fn set_auto_model(&mut self, choice: Option<(String, String)>) -> Result<String> {
        if let Some((provider, _)) = &choice {
            Provider::parse(provider)?;
        }
        self.settings.auto_model = choice;
        self.save_settings()?;
        Ok(match &self.settings.auto_model {
            Some((provider, model)) => format!("Automatic work uses {provider} · {model} from the next job on."),
            None => "Automatic work uses whichever plan has the most left.".into(),
        })
    }

    /// The provider and model for the next automatic job, if it may run now.
    fn pick_model(&self) -> Result<Pick> {
        let usable = |id: &str| self.providers.iter().find(|status| status.available && status.provider == id);
        ensure!(!self.providers.is_empty(), "still looking for Claude, Codex and Ollama");
        if let Some((id, model)) = &self.settings.auto_model {
            let provider = Provider::parse(id)?;
            ensure!(
                usable(id).is_some_and(|status| status.models.contains(model)),
                "{} · {model}, the model you chose, is not available right now. Choose another above, or check Settings",
                provider.label()
            );
            admission::may_run(provider, Some(model))?;
            return Ok(Pick { provider, model: model.clone(), left: None });
        }
        let plans: Vec<Provider> = [Provider::Claude, Provider::OpenAi]
            .into_iter()
            .filter(|provider| usable(provider.id()).is_some())
            .collect();
        if plans.is_empty()
            && let Some(model) = usable("ollama").and_then(|s| s.models.iter().find(|m| !m.contains('|')))
        {
            return Ok(Pick { provider: Provider::Ollama, model: model.clone(), left: None });
        }
        let (provider, left) = admission::most_left(&plans)?;
        let models = &usable(provider.id()).context("the plan is gone")?.models;
        let model = models.iter().find(|model| *model == "default").or_else(|| models.first());
        Ok(Pick { provider, model: model.map_or_else(|| "default".into(), String::clone), left })
    }

    /// Runs on the existing desktop worker, independently of which page is visible.
    pub(crate) fn poll_auto(&mut self) -> bool {
        let online = !self.owner_stopped && self.supervisor_online();
        self.poll_auto_with(online, Self::pick_model)
    }

    fn poll_auto_with(&mut self, online: bool, pick: impl FnOnce(&Self) -> Result<Pick>) -> bool {
        if !self.settings.auto_assign {
            return false;
        }
        let status = self.assign_next(online, pick).unwrap_or_else(|error| format!("On, but waiting: {error:#}"));
        let changed = status != self.auto_status;
        self.auto_status = status;
        changed
    }

    fn assign_next(&mut self, online: bool, pick: impl FnOnce(&Self) -> Result<Pick>) -> Result<String> {
        ensure!(
            self.settings.priority_folders.iter().any(Option::is_some),
            "choose at least one priority folder above"
        );
        let policy = PathBuf::from(
            self.settings
                .policy
                .as_ref()
                .context("add a folder on the Folders page, so models have a place to work")?,
        );
        asscode_policy::profile::Profile::load(&policy).context("the Folders page needs a look")?;
        let tasks = Queue::open(&self.store, true)?.list(true)?;
        if let Some(current) = tasks
            .iter()
            .find(|task| task.handoff_key.is_some() && matches!(task.state.as_str(), "queued" | "starting" | "running"))
        {
            let waits = if online { "" } else { " (press Start supervisor to run it)" };
            return Ok(format!("On. {}: {}{waits}", display_state(&current.state), current.title));
        }
        // Its own newest job went wrong: the next brief may build on it, so the owner looks first.
        let made = |task: &&Task| {
            task.key
                .strip_prefix(asscode_core::queue::AUTO_HANDOFF)
                .and_then(|key| key.rsplit('-').next()?.parse().ok())
        };
        if let Some(last) = tasks
            .iter()
            .filter(|task| made(task).is_some())
            .max_by_key(|task| made(task).unwrap_or(0u128))
            .filter(|task| matches!(task.state.as_str(), "failed" | "blocked" | "paused" | "needs_revision"))
        {
            return Ok(format!(
                "On, but stopped at \"{}\" ({}). Open it in Review and choose Retry step or Cancel task; then it goes on.",
                last.title,
                display_state(&last.state)
            ));
        }
        ensure!(online, "the supervisor is stopped. Press Start supervisor in the side panel");
        // Titles only; a damaged ledger holds nothing up.
        let _ = self.import_roots();
        let briefs = self.briefs()?;
        let (mut unusable, mut job) = (Vec::new(), None);
        for brief in briefs.iter().filter(|brief| brief.ready()) {
            match read_brief(&brief.path) {
                Ok(text) => {
                    let title: String = brief.title.chars().filter(|c| !c.is_control()).take(120).collect();
                    job = Some((brief, title, brief_prompt(&text, false)));
                    break;
                }
                Err(why) => unusable.push(format!("{} ({why})", brief.path.file_name().unwrap_or_default().display())),
            }
        }
        let Some((brief, title, prompt)) = job else {
            if !unusable.is_empty() {
                bail!("these briefs cannot be used: {}", unusable.join(", "));
            }
            return Ok(if briefs.is_empty() {
                "On. Your priority folders have no briefs (.md files) yet.".into()
            } else {
                format!(
                    "On. All {} brief(s) have been given to a job. Add a brief, or use Queue this brief to run one again.",
                    briefs.len()
                )
            });
        };
        let Pick { provider, model, left } = pick(self)?;
        self.local(
            title.clone(),
            prompt,
            provider.id().into(),
            model.clone(),
            brief.level as i32,
            None,
            None,
            Some(brief.key.clone()),
            Some(policy),
            true,
        )?;
        let left = left.map(|left| format!(", {left:.0}% of its plan left")).unwrap_or_default();
        let model = if model == "default" { String::new() } else { format!(" · {model}") };
        Ok(format!(
            "On. Starting {} priority: {title} ({}{model}{left})",
            LEVELS[brief.level].to_lowercase(),
            provider.label()
        ))
    }
}

/// What the next automatic job runs on.
struct Pick {
    provider: Provider,
    model: String,
    /// Share of the plan left, when AssCode chose by it.
    left: Option<f64>,
}

/// The brief's text, or why it cannot be given to a model.
fn read_brief(file: &Path) -> std::result::Result<String, &'static str> {
    const LIMIT: u64 = 60 * 1024;
    if asscode_policy::secrets::looks_secret(Path::new(file.file_name().unwrap_or_default())) {
        return Err("its name looks like a secret");
    }
    if asscode_policy::secrets::is_rules_file(file) {
        return Err("a rule file, not a brief");
    }
    let unreadable = "could not be read";
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(|_| unreadable)?;
    let info = file.metadata().map_err(|_| unreadable)?;
    if !info.is_file() {
        return Err("not a normal file");
    }
    if info.len() > LIMIT {
        return Err("longer than 60 KiB");
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text).map_err(|_| "not a text file")?;
    if text.trim().is_empty() {
        return Err("empty");
    }
    if text.contains('\0') { Err("not a text file") } else { Ok(text) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asscode_core::queue::Outcome;

    struct Desk {
        _dir: tempfile::TempDir,
        root: PathBuf,
        store: PathBuf,
        policy: PathBuf,
    }

    fn desk(files: &[&str]) -> Desk {
        let dir = tempfile::tempdir_in("/tmp/opencode").unwrap();
        let root = dir.path().canonicalize().unwrap().join("briefs");
        for file in files {
            fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            fs::write(root.join(file), format!("work on {file}")).unwrap();
        }
        let policy = dir.path().join("policy.toml");
        let project = dir.path().join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(&policy, format!("version = 1\nworkspace = {project:?}\nprotected = []\n[commands]\n")).unwrap();
        Desk { store: dir.path().join("store"), _dir: dir, root, policy }
    }

    impl Desk {
        fn open(&self) -> Backend {
            let mut backend = Backend::open(self.store.clone()).unwrap();
            backend.navigate(1);
            backend.providers = ["claude", "openai"]
                .map(|id| asscode_providers::Status {
                    provider: id.into(),
                    label: id.into(),
                    available: true,
                    models: vec!["default".into()],
                    ..Default::default()
                })
                .into();
            backend
        }

        fn assign(&self, backend: &mut Backend, level: usize, folder: &str) {
            let folder = Some(self.root.join(folder).display().to_string());
            backend.apply(Action::PriorityFolder { level, folder }).unwrap();
        }

        fn ledger(&self, entries: Value) -> Vec<u8> {
            let bytes = serde_json::to_vec(&json!({"version": 1, "entries": entries})).unwrap();
            fs::create_dir_all(self.root.join(".handoffs")).unwrap();
            fs::write(self.root.join(".handoffs/ledger.json"), &bytes).unwrap();
            bytes
        }
    }

    fn claude(_: &Backend) -> Result<Pick> {
        Ok(Pick { provider: Provider::Claude, model: "default".into(), left: Some(40.0) })
    }

    #[test]
    fn the_switch_always_takes_and_says_what_is_missing() {
        let desk = desk(&["normal/A.md"]);
        let mut backend = desk.open();
        let line = |backend: &Backend| backend.view().unwrap().auto_status;
        assert!(!backend.view().unwrap().auto_on);
        backend.apply(Action::AutoAssign(true)).unwrap();
        assert!(backend.view().unwrap().auto_on, "on, though nothing is set up yet");
        backend.poll_auto_with(true, |_| panic!());
        assert!(line(&backend).contains("priority folder"), "{}", line(&backend));
        desk.assign(&mut backend, 1, "normal");
        backend.poll_auto_with(true, |_| panic!());
        assert!(line(&backend).contains("Folders page"), "{}", line(&backend));
        backend.apply(Action::Folders(Some(desk.policy.display().to_string()))).unwrap();
        // "Let it use AssCode tools" in New job is about New job.
        backend.apply(Action::RememberTools(false)).unwrap();
        backend.poll_auto_with(false, |_| panic!());
        assert!(line(&backend).contains("Start supervisor"), "{}", line(&backend));
        backend.poll_auto_with(true, |_| bail!("Claude has 3% left"));
        assert!(line(&backend).contains("Claude has 3% left"));
        assert!(Queue::open(&desk.store, true).unwrap().list(true).unwrap().is_empty());
        // Still on in the next window, with the folder.
        let mut again = desk.open();
        assert!(again.view().unwrap().auto_on && again.view().unwrap().priority_folders[1].ends_with("/normal"));
        again.poll_auto_with(true, claude);
        assert!(line(&again).contains("Starting normal priority: A"), "{}", line(&again));
        again.apply(Action::AutoAssign(false)).unwrap();
        assert!(!again.poll_auto_with(true, |_| panic!()) && !desk.open().view().unwrap().auto_on);
    }

    #[test]
    fn high_goes_before_normal_before_low_and_the_page_shows_the_same_list() {
        let desk = desk(&["l/Z.md", "n/B.md", "n/sub/C.md", "h/Y.md", "h/README.md", "h/.hidden.md", "elsewhere/X.md"]);
        std::os::unix::fs::symlink(desk.root.join("elsewhere/X.md"), desk.root.join("h/Link.md")).unwrap();
        let mut backend = desk.open();
        assert!(backend.view().unwrap().detail.contains("priority"));
        backend.apply(Action::Folders(Some(desk.policy.display().to_string()))).unwrap();
        for (level, folder) in ["h", "n", "l"].into_iter().enumerate() {
            desk.assign(&mut backend, level, folder);
        }
        let same = Action::PriorityFolder { level: 2, folder: Some(desk.root.join("h").display().to_string()) };
        assert!(backend.apply(same).unwrap_err().to_string().contains("already your high"));
        let rows: Vec<String> = backend.view().unwrap().rows.iter().map(|row| row.title.clone()).collect();
        assert_eq!(rows, ["Y", "B", "C", "Z"]);
        assert!(backend.view().unwrap().auto_status.contains("1 high, 2 normal, 1 low"));
        backend.apply(Action::AutoAssign(true)).unwrap();
        let mut queue = Queue::open(&desk.store, true).unwrap();
        for title in ["Y", "B", "C", "Z"] {
            backend.poll_auto_with(true, claude);
            backend.poll_auto_with(true, |_| panic!("one at a time"));
            let claim = queue.claim(false).unwrap().unwrap();
            assert_eq!(queue.spec(&claim.key).unwrap().title, title);
            let Step::Provider { provider, policy, prompt, .. } = claim.step else { panic!() };
            assert_eq!((provider, policy.as_ref()), (Provider::Claude, Some(&desk.policy)));
            assert!(fs::read_to_string(prompt).unwrap().contains(&format!("{title}.md")));
            queue.finish(&claim.key, Outcome::Complete, None).unwrap();
        }
        backend.poll_auto_with(true, |_| panic!());
        assert!(backend.auto_status.contains("All 4 brief(s) have been given to a job"), "{}", backend.auto_status);
        assert!(backend.view().unwrap().rows.iter().all(|row| row.state.starts_with("job ")));
        // Cleared: gone from the page, the files stay.
        backend.apply(Action::PriorityFolder { level: 0, folder: None }).unwrap();
        assert_eq!(backend.view().unwrap().rows.len(), 3);
        assert!(desk.root.join("h/Y.md").is_file());
    }

    /// What is in the folder is the work: not registered, done or archived in a ledger, or a broken ledger.
    #[test]
    fn nothing_a_ledger_says_holds_a_brief_back() {
        let desk = desk(&["n/A-done.md", "n/B-busy.md", "n/C-old.md", "n/D-unregistered.md"]);
        let entry = |file: &str, status: &str, archived: Option<&str>| json!({"file": file, "title": file, "status": status, "archived": archived});
        let before = desk.ledger(json!([
            entry("n/A-done.md", "done", None),
            entry("n/B-busy.md", "in_progress", None),
            entry("n/C-old.md", "open", Some("yesterday")),
            entry("n/Gone.md", "open", None),
        ]));
        let mut backend = desk.open();
        backend.apply(Action::Folders(Some(desk.policy.display().to_string()))).unwrap();
        desk.assign(&mut backend, 1, "n");
        assert!(backend.view().unwrap().rows.iter().all(|row| row.state.starts_with("ready")));
        backend.apply(Action::AutoAssign(true)).unwrap();
        let mut queue = Queue::open(&desk.store, true).unwrap();
        for title in ["n/A-done.md", "n/B-busy.md", "n/C-old.md"] {
            backend.poll_auto_with(true, claude);
            let claim = queue.claim(false).unwrap().unwrap();
            assert_eq!(queue.spec(&claim.key).unwrap().title, title, "{}", backend.auto_status);
            queue.finish(&claim.key, Outcome::Complete, None).unwrap();
        }
        assert_eq!(before, fs::read(desk.root.join(".handoffs/ledger.json")).unwrap(), "never written");
        fs::write(desk.root.join(".handoffs/ledger.json"), "broken").unwrap();
        backend.poll_auto_with(true, claude);
        let claim = queue.claim(false).unwrap().unwrap();
        assert_eq!(queue.spec(&claim.key).unwrap().title, "D-unregistered");
        queue.finish(&claim.key, Outcome::Complete, None).unwrap();
        // Registered afterwards: still the same brief, not a new one.
        desk.ledger(json!([entry("n/D-unregistered.md", "open", None)]));
        backend.poll_auto_with(true, |_| panic!("given twice"));
        assert!(backend.auto_status.contains("All 4"), "{}", backend.auto_status);
    }

    #[test]
    fn a_failed_job_stops_the_line_until_the_owner_decides() {
        let desk = desk(&["h/A.md", "h/B.md"]);
        let mut backend = desk.open();
        backend.apply(Action::Folders(Some(desk.policy.display().to_string()))).unwrap();
        desk.assign(&mut backend, 0, "h");
        backend.apply(Action::AutoAssign(true)).unwrap();
        backend.poll_auto_with(true, claude);
        let mut queue = Queue::open(&desk.store, true).unwrap();
        let first = queue.claim(false).unwrap().unwrap();
        queue.finish(&first.key, Outcome::Failed, None).unwrap();
        let mut backend = desk.open();
        backend.poll_auto_with(true, |_| panic!());
        assert!(backend.auto_status.contains("stopped at \"A\""), "{}", backend.auto_status);
        queue.change(&first.key, "cancel", "test").unwrap();
        backend.poll_auto_with(true, claude);
        assert!(backend.auto_status.contains("high priority: B"), "{}", backend.auto_status);
    }

    #[test]
    fn the_owner_chooses_the_model_and_files_that_cannot_be_used_are_named() {
        let desk = desk(&["n/A.md"]);
        fs::write(desk.root.join("n/Empty.md"), " ").unwrap();
        fs::write(desk.root.join("n/Long.md"), "x".repeat(70_000)).unwrap();
        let mut backend = desk.open();
        backend.providers.push(asscode_providers::Status {
            provider: "ollama".into(),
            label: "Ollama".into(),
            available: true,
            models: vec!["qwen".into()],
            ..Default::default()
        });
        backend.apply(Action::Folders(Some(desk.policy.display().to_string()))).unwrap();
        desk.assign(&mut backend, 1, "n");
        backend.apply(Action::AutoAssign(true)).unwrap();
        let choose = |id: &str, model: &str| Action::AutoModel(Some((id.into(), model.into())));
        assert!(backend.apply(choose("nobody", "x")).is_err());
        backend.apply(choose("claude", "gone")).unwrap();
        backend.poll_auto_with(true, Backend::pick_model);
        assert!(backend.auto_status.contains("Claude · gone, the model you chose"), "{}", backend.auto_status);
        backend.apply(choose("ollama", "qwen")).unwrap();
        assert_eq!(desk.open().view().unwrap().auto_model, Some(("ollama".into(), "qwen".into())), "remembered");
        backend.poll_auto_with(true, Backend::pick_model);
        let mut queue = Queue::open(&desk.store, true).unwrap();
        let claim = queue.claim(false).unwrap().unwrap();
        let Step::Provider { provider, model, .. } = claim.step else { panic!() };
        assert_eq!((provider, model.as_deref()), (Provider::Ollama, Some("qwen")));
        queue.finish(&claim.key, Outcome::Complete, None).unwrap();
        backend.poll_auto_with(true, |_| panic!());
        assert!(backend.auto_status.contains("Empty.md (empty), Long.md (longer"), "{}", backend.auto_status);
    }
}
