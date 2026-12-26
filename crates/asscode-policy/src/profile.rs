use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    version: u32,
    /// The folders models may work in (absolute). Older policies name one `workspace` instead.
    #[serde(default)]
    pub folders: Vec<PathBuf>,
    /// The common parent of `folders` (computed on load; tool paths are relative to it). With one folder, that folder.
    #[serde(default)]
    pub workspace: PathBuf,
    #[serde(default)]
    pub protected: Vec<PathBuf>,
    #[serde(default)]
    pub commands: BTreeMap<String, ApprovedCommand>,
    /// Host paths the bash sandbox may read (toolchains, an engine install), mounted read-only at the same place.
    #[serde(default)]
    pub read_only: Vec<PathBuf>,
    /// Globs of workspace paths whose changes stay in the bash sandbox (build output) instead of coming back.
    /// Default: git-ignored paths; for an Unreal project without git, Binaries/, Intermediate/, Saved/ and
    /// DerivedDataCache/ (also inside plugins).
    #[serde(default)]
    pub sandbox_only: Vec<String>,
    /// The owner's own MCP servers (for example an Unreal editor server), passed to the model only when the
    /// "my own MCP servers" setting is on, and only with the tools listed.
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, ExternalServer>,
    /// Both the configured and resolved header paths inside the workspace, even for ordinary-looking names.
    #[serde(skip)]
    pub header_paths: Vec<PathBuf>,
    /// Workspace paths models may never see: not read, listed, searched or visible in bash (protected paths may be
    /// read but never changed).
    #[serde(default)]
    pub hidden: Vec<PathBuf>,
    /// Files the built-in secret guard would hide that this workspace's models may use anyway (exact paths).
    #[serde(default)]
    pub secrets_allowed: Vec<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalServer {
    /// Streamable HTTP endpoint (loopback, or https).
    pub url: Option<String>,
    /// Or a stdio server: absolute program path and its arguments.
    pub command: Option<PathBuf>,
    #[serde(default)]
    pub args: Vec<String>,
    /// HTTP headers whose values are read from files at job start (tokens stay out of the policy and logs).
    #[serde(default)]
    pub headers_from_files: BTreeMap<String, PathBuf>,
    /// The only tools of this server the model may use.
    pub tools: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedCommand {
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub inputs: Vec<PathBuf>,
    pub timeout_ms: u64,
    pub approval: Approval,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Routine,
    Required,
}

impl ApprovedCommand {
    pub fn requires_approval(&self) -> bool {
        self.approval == Approval::Required
            || self.program.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                matches!(
                    name,
                    "sudo"
                        | "doas"
                        | "pkexec"
                        | "pacman"
                        | "apt"
                        | "apt-get"
                        | "dnf"
                        | "zypper"
                        | "rpm"
                        | "modprobe"
                        | "insmod"
                        | "rmmod"
                        | "dkms"
                        | "mkinitcpio"
                        | "dracut"
                        | "sysctl"
                )
            })
    }
}

impl Profile {
    pub fn load(path: &Path) -> Result<(Self, String)> {
        let path = path.canonicalize().context("could not resolve operator policy")?;
        let bytes = fs::read(&path).context("could not read operator policy")?;
        ensure!(bytes.len() <= 128 * 1024, "operator policy is larger than 128 KiB");
        let mut policy: Self = toml::from_str(std::str::from_utf8(&bytes)?).context("invalid TOML policy")?;
        ensure!(policy.version == 1, "unsupported policy format version");
        if policy.folders.is_empty() {
            ensure!(!policy.workspace.as_os_str().is_empty(), "the policy names no folders");
            policy.folders = vec![policy.workspace.clone()];
        }
        ensure!(policy.folders.len() <= 64, "at most 64 folders");
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut folders = Vec::new();
        for folder in &policy.folders {
            ensure!(folder.is_absolute(), "folder paths must be absolute: {}", folder.display());
            let real =
                folder.canonicalize().with_context(|| format!("the folder {} does not exist", folder.display()))?;
            ensure!(real.is_dir(), "{} is not a folder", real.display());
            // The owner's choice is the rule: no folder is refused for what it is or what it contains (the home
            // folder, settings, another app's folder). What keeps a wide folder safe is below, not a refusal here.
            folders.push(real);
        }
        // AssCode's own rules and records (this policy, its settings, its store) are not part of what a shared folder
        // shares: inside one they are hidden, so sharing a folder never hands a model the rules it runs under.
        let mut own = vec![path.clone()];
        if let Some(home) = &home {
            own.push(home.join(".config/asscode"));
            own.push(home.join(".local/share/asscode"));
        }
        for (variable, inner) in [("XDG_CONFIG_HOME", "asscode"), ("XDG_DATA_HOME", "asscode")] {
            if let Some(base) = std::env::var_os(variable).map(PathBuf::from).filter(|base| base.is_absolute()) {
                own.push(base.join(inner));
            }
        }
        for inner in own {
            let inner = inner.canonicalize().unwrap_or(inner);
            if folders.iter().any(|folder| inner.starts_with(folder)) && !policy.hidden.contains(&inner) {
                policy.hidden.push(inner);
            }
        }
        // A folder inside another one adds nothing.
        folders.sort();
        folders.dedup();
        let mut kept: Vec<PathBuf> = Vec::new();
        for folder in folders {
            if !kept.iter().any(|outer| folder.starts_with(outer)) {
                kept.push(folder);
            }
        }
        policy.workspace = common_parent(&kept);
        policy.folders = kept;
        for (name, server) in &policy.mcp_servers {
            ensure!(
                !name.is_empty()
                    && name.len() <= 40
                    && name != "asscode"
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'),
                "MCP server names must be short lower-case words (and not \"asscode\")"
            );
            ensure!(server.url.is_some() != server.command.is_some(), "MCP server {name}: give either url or command");
            if let Some(url) = &server.url {
                let loopback = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
                    .iter()
                    .any(|prefix| url.starts_with(prefix));
                ensure!(
                    loopback || url.starts_with("https://"),
                    "MCP server {name}: url must be https:// or a loopback http:// address"
                );
            }
            if let Some(command) = &server.command {
                ensure!(command.is_absolute(), "MCP server {name}: command must be an absolute path");
            }
            ensure!(server.command.is_some() || server.args.is_empty(), "MCP server {name}: args need a command");
            ensure!(
                !server.tools.is_empty() && server.tools.len() <= 64,
                "MCP server {name}: list the tools the model may use"
            );
            for tool in &server.tools {
                ensure!(
                    !tool.is_empty()
                        && tool.len() <= 64
                        && tool.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
                    "MCP server {name}: invalid tool name {tool:?}"
                );
            }
            for (header, file) in &server.headers_from_files {
                ensure!(server.url.is_some(), "MCP server {name}: headers only apply to url servers");
                ensure!(
                    header.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
                    "MCP server {name}: invalid header name"
                );
                ensure!(file.is_absolute(), "MCP server {name}: header files must be absolute paths");
                for path in std::iter::once(file.clone()).chain(file.canonicalize().ok()) {
                    if let Ok(relative) = path.strip_prefix(&policy.workspace)
                        && relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                        && !policy.header_paths.iter().any(|known| known == relative)
                    {
                        policy.header_paths.push(relative.to_owned());
                    }
                }
            }
        }
        for path in &policy.read_only {
            ensure!(path.is_absolute(), "read_only paths must be absolute");
            ensure!(
                path != Path::new("/")
                    && Some(path) != home.as_ref()
                    && !policy.folders.iter().any(|folder| path.starts_with(folder)),
                "read_only must name specific folders (not /, your home folder or the workspace)"
            );
            for secret in
                [".ssh", ".gnupg", ".password-store", ".local/share/keyrings", ".config/asscode", ".claude", ".codex"]
            {
                if let Some(home) = &home {
                    ensure!(
                        !home.join(secret).starts_with(path) && !path.starts_with(home.join(secret)),
                        "read_only must not expose {secret}"
                    );
                }
            }
        }
        let mut digest = Sha256::new();
        digest.update(&bytes);
        digest.update([0]);
        for folder in &policy.folders {
            digest.update(folder.as_os_str().as_encoded_bytes());
            digest.update([0]);
        }
        Ok((policy, format!("{:x}", digest.finalize())))
    }

    /// Each folder relative to `workspace` (an empty path when there is only one folder).
    pub fn folder_roots(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|folder| folder.strip_prefix(&self.workspace).unwrap_or(folder).to_path_buf()).collect()
    }

    /// A workspace-relative path inside one of the folders.
    pub fn in_folders(&self, relative: &Path) -> bool {
        self.folder_roots().iter().any(|root| relative.starts_with(root))
    }

    /// A workspace-relative path that is a folder leading to one of the folders (the root included): listable, so
    /// models can find their way, but nothing in it except the way down is visible.
    pub fn leads_to_folder(&self, relative: &Path) -> bool {
        self.folder_roots().iter().any(|root| root.starts_with(relative) && root != relative)
    }

    /// The folders for people: the full path of a single folder, else the folders' names ("Documents, projects").
    pub fn describe(&self) -> String {
        match self.folders.as_slice() {
            [one] => one.display().to_string(),
            many => many
                .iter()
                .map(|folder| {
                    folder
                        .file_name()
                        .map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned())
                })
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// An absolute (real) path inside one of the folders.
    pub fn contains(&self, real: &Path) -> bool {
        self.folders.iter().any(|folder| real.starts_with(folder))
    }

    pub fn command(&self, name: &str) -> Result<&ApprovedCommand> {
        let command = self.commands.get(name).context("command is not registered in the operator policy")?;
        ensure!(
            command.args.len() <= 64 && command.args.iter().all(|item| item.len() <= 8192 && !item.contains('\0')),
            "invalid registered command arguments"
        );
        for input in &command.inputs {
            ensure!(
                !self.protected.iter().any(|path| input.starts_with(path)),
                "command cannot read a protected input"
            );
        }
        Ok(command)
    }
}

/// The deepest folder containing all of `folders` (the folder itself when there is one).
fn common_parent(folders: &[PathBuf]) -> PathBuf {
    let Some(first) = folders.first() else { return PathBuf::new() };
    if folders.len() == 1 {
        return first.clone();
    }
    let mut parent = first.clone();
    while !folders.iter().all(|folder| folder.starts_with(&parent)) {
        if !parent.pop() {
            break;
        }
    }
    parent
}
