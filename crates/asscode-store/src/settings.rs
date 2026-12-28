//! Owner settings shared by the desktop and the tool server (`STORE/settings.json`), read on every use so a change
//! applies to the next tool call. Everything is off until the owner switches it on.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Sandboxed bash commands may use the network (outgoing only; listening is always blocked).
    pub network: bool,
    /// Pass the owner's own MCP servers from the policy (for example an Unreal editor server) to the model.
    pub external_mcp: bool,
    /// Models with tools keep SESSION.md and FILETREE.md in the workspace up to date.
    pub session_logs: bool,
    /// Models may search the web and read public web pages (AssCode's web_search and web_fetch).
    pub web: bool,
    /// Sandboxed bash commands may use the GPU (/dev/dri and a read-only /sys): Blender, Vulkan, GPU renders and bakes.
    pub gpu: bool,
    /// Allow an explicit VM sandbox to use /dev/kvm. Ordinary Bash never receives it.
    pub kvm: bool,
    /// Models may show the owner a short notification and say it aloud (tell_owner).
    pub announce: bool,
    /// A model may run a command on the owner's real desktop, outside the sandbox (bash with `desktop`): the Unreal
    /// editor through the one-editor guard, GPU applications, long test runs. AssCode cannot undo what such a command
    /// changes, and hidden or protected paths are not kept from it.
    pub desktop: bool,
    /// Files whose names look like secrets stay on disk, visible to the programs a model runs, and the file tools
    /// never show their contents. Off: such files are left out of the sandbox and of every tool entirely. The owner's
    /// own hidden list is hidden either way.
    pub soft_secrets: bool,
    /// A folder on a drive for what must outlive a restart (results, builds under 1 GiB): every sandbox gets its own
    /// folder in it at /scratch. AssCode keeps its `runs/` and `logs/` under 50 GiB, oldest out first; folders with
    /// a KEEP file stay and do not count. None: no /scratch.
    pub scratch: Option<PathBuf>,
}

/// AssCode's own instructions for every model (`~/.config/asscode/AGENTS.md`), edited on the Settings page.
pub fn global_instructions_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("asscode/AGENTS.md"))
}

fn path(store: &Path) -> PathBuf {
    store.join("settings.json")
}

pub fn load(store: &Path) -> Settings {
    fs::read(path(store)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn save(store: &Path, settings: &Settings) -> Result<()> {
    let target = path(store);
    let temporary = store.join("settings.json.new");
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    file.write_all(&serde_json::to_vec_pretty(settings)?)?;
    file.sync_all()?;
    fs::rename(temporary, target).context("could not save settings")?;
    Ok(())
}

/// A tool call that needed something switched off; the desktop asks the owner.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Request {
    pub id: String,
    /// The setting that would have been needed, e.g. "network".
    pub setting: String,
    pub reason: String,
    pub time: u64,
}

fn requests(store: &Path) -> PathBuf {
    store.join("requests")
}

/// Record that a call needed `setting` (at most one pending request per setting). Returns the request id.
pub fn request(store: &Path, setting: &str, reason: &str) -> Result<String> {
    let dir = requests(store);
    fs::create_dir_all(&dir)?;
    if let Some(existing) = pending(store).into_iter().find(|request| request.setting == setting) {
        return Ok(existing.id);
    }
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let request = Request {
        id: format!("{setting}-{time}"),
        setting: setting.into(),
        reason: reason.chars().take(500).collect(),
        time: (time / 1_000_000_000) as u64,
    };
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(format!("{}.json", request.id)))?;
    file.write_all(&serde_json::to_vec(&request)?)?;
    Ok(request.id)
}

/// Whether a request is still waiting for the owner.
pub fn is_pending(store: &Path, id: &str) -> bool {
    requests(store).join(format!("{id}.json")).exists()
}

pub fn pending(store: &Path) -> Vec<Request> {
    let mut found: Vec<Request> = fs::read_dir(requests(store))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| serde_json::from_slice(&fs::read(entry.path()).ok()?).ok())
        .collect();
    found.sort_by_key(|request| request.time);
    found
}

/// The owner answered: drop the request (the setting itself is changed with `save`).
pub fn answer(store: &Path, id: &str) -> Result<()> {
    anyhow::ensure!(
        id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "bad request id"
    );
    match fs::remove_file(requests(store).join(format!("{id}.json"))) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
