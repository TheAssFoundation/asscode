//! `~/.config/asscode/providers.toml` (all keys optional):
//!
//! ```toml
//! # Admission before every Claude/OpenAI job:
//! #   "auto"        use the Usage Meter's plan-limit readings when they exist, otherwise rely on the plan login
//! #   "usage-meter" require fresh Usage Meter readings; refuse when they are missing (fail closed)
//! #   "none"        no quota check (the plan login is still required)
//! admission = "auto"
//! min_remaining_percent = 5
//! ollama_url = "http://127.0.0.1:11434"
//! # An installed operator guard always applies. Legacy "off" cannot override it.
//! ollama_guard = "auto"
//! # Through the guard: run on the CPU (slow) instead of refusing while the GPU is busy (a game, Unreal, Blender)
//! ollama_allow_cpu = false
//! ```
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{env, fs, io::ErrorKind, path::PathBuf};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub admission: String,
    pub min_remaining_percent: f64,
    pub local_policy_version: u8,
    pub local_only: bool,
    pub ollama_network: bool,
    pub ollama_url: String,
    pub ollama_guard: String,
    pub ollama_allow_cpu: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            admission: "auto".into(),
            min_remaining_percent: 5.0,
            local_policy_version: 1,
            local_only: false,
            ollama_network: false,
            ollama_url: "http://127.0.0.1:11434".into(),
            ollama_guard: "auto".into(),
            ollama_allow_cpu: false,
        }
    }
}

pub fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).filter(|path| path.is_absolute())
}

pub fn path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home().map(|home| home.join(".config")))?;
    Some(base.join("asscode/providers.toml"))
}

impl Config {
    pub fn load() -> Result<Self> {
        let Some(path) = path() else { return Ok(Self::default()) };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
        };
        let config: Self = toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
        ensure!(
            matches!(config.admission.as_str(), "auto" | "usage-meter" | "none"),
            "admission must be \"auto\", \"usage-meter\" or \"none\""
        );
        ensure!(matches!(config.ollama_guard.as_str(), "auto" | "off"), "ollama_guard must be \"auto\" or \"off\"");
        ensure!((0.0..=100.0).contains(&config.min_remaining_percent), "min_remaining_percent must be 0-100");
        ensure!(!(config.local_only && config.ollama_network), "Local-only profile cannot use a network server");
        ensure!(config.local_policy_version == 1, "Unsupported local policy version");
        ensure!(config.ollama_url.starts_with("http://"), "ollama_url must be an http:// address");
        Ok(config)
    }
}

/// The operator's local-model guard (one resident model, GPU admission), when installed.
pub fn ollama_guard(_config: &Config) -> Option<PathBuf> {
    let guard = home()?.join(".config/agent-rules/bin/intern");
    guard.is_file().then_some(guard)
}
