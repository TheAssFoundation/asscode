//! Ollama's transport and policy are independent. Model choice IDs survive queue and chat serialization.
use crate::{Config, Stop, config, dispatch, http};
use anyhow::{Context, Result, ensure};
use asscode_store::storage::write_private;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

pub fn on_device(v: &Value) -> bool {
    ["remote_host", "remote_model"].iter().all(|k| v.get(k).is_none_or(|x| x == ""))
}
fn valid(tag: &str) -> bool {
    let Some((name, version)) = tag.split_once(':') else { return false };
    let atom = |x: &str| {
        !x.is_empty() && x != "." && x != ".." && x.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    name.split('/').all(atom)
        && atom(version)
        && !matches!(version.to_ascii_lowercase().as_str(), "cloud" | "local")
        && !version.to_ascii_lowercase().ends_with("-cloud")
}
pub fn limited(model: Option<&str>) -> bool {
    model.is_some_and(|m| m.starts_with("one|") || m.starts_with("launch|"))
}
fn state(url: &str) -> Result<String> {
    http::origin(url)?;
    let v = http::metadata(url, "/api/version", None)?;
    let version = v["version"].as_str().filter(|s| !s.is_empty()).context("Unknown Ollama version")?;
    ensure!(
        http::metadata(url, "/api/status", None)?["cloud"]["disabled"] == true,
        "Ollama {version} reachable. Local routing unconfirmed. Set OLLAMA_NO_CLOUD=1 on the daemon service, then verify /api/status"
    );
    Ok(version.to_owned())
}
fn inventory(url: &str, tag: &str) -> Result<String> {
    ensure!(valid(tag), "Select an installed model with an explicit ordinary tag");
    let tags = http::metadata(url, "/api/tags", None)?;
    let mut rows = tags["models"].as_array().context("Missing model inventory")?.iter().filter(|m| m["name"] == tag);
    let row = rows.next().context("Selected model is not installed. No download attempted")?;
    ensure!(
        rows.next().is_none() && row.get("model").is_none_or(|v| v == tag) && on_device(row),
        "Ambiguous or remote model"
    );
    let hash = row["digest"].as_str().context("Missing model digest")?;
    let hash = hash.strip_prefix("sha256:").unwrap_or(hash);
    ensure!(hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()), "Invalid model digest");
    Ok(hash.into())
}
pub fn identity(url: &str, tag: &str) -> Result<Value> {
    let version = state(url)?;
    let digest = inventory(url, tag)?;
    let show = http::metadata(url, "/api/show", Some(&json!({"model":format!("{tag}:local")})))?;
    let caps = show["capabilities"].as_array().context("Missing model capabilities")?;
    ensure!(on_device(&show) && caps.iter().any(|v| v == "completion"), "Remote or non-text model");
    let license = show["license"]
        .as_str()
        .and_then(|s| s.lines().find(|x| !x.trim().is_empty()))
        .unwrap_or("unknown")
        .trim()
        .chars()
        .take(100)
        .collect::<String>();
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    show["template"].to_string().hash(&mut h);
    Ok(
        json!({"version":version,"model":tag,"digest":digest,"license":license,"template":h.finish(),"quantization":show["details"]["quantization_level"],"thinking":caps.iter().any(|x|x=="thinking"),"cloud_disabled":true,"context_requested":4096}),
    )
}
pub fn discover(config: &Config, status: &mut crate::Status) -> Result<()> {
    let url = &config.ollama_url;
    let guarded = config::ollama_guard(config).is_some();
    if !config.ollama_network {
        http::origin(url)?;
    } else {
        ensure!(!guarded, "Guard requires its own loopback daemon");
    }
    let tags = http::ollama_models(url)?;
    ensure!(!tags.is_empty(), "Ollama reachable, no installed models");
    if !config.ollama_network {
        state(url)?;
    }
    for tag in tags {
        if tag.contains('|') {
            continue;
        }
        if config.ollama_network {
            status.models.push(format!("network|{tag}"));
            status.model_labels.push(format!("Network · costs unknown · {tag}"));
            continue;
        }
        if !valid(&tag) {
            continue;
        }
        for (prefix, label) in [
            ("", "Local only · Agent"),
            ("web|", "Local + web · Agent"),
            if guarded { ("launch|", "Local only · One CLI launch") } else { ("one|", "Local only · One request") },
        ] {
            status.models.push(format!("{prefix}{tag}"));
            status.model_labels.push(format!("{tag} · {label}"));
        }
    }
    ensure!(!status.models.is_empty(), "No eligible models");
    status.available = true;
    if config.ollama_network {
        status.label = "Ollama (network)".into()
    }
    status.account = if config.ollama_network {
        "Network server · privacy and price unverified"
    } else if guarded {
        "Local daemon · operator guard"
    } else {
        "Local daemon · direct"
    }
    .into();
    status.note="Discovery only. Model and task checks are separate. Local + web sends public terms and URLs outside the PC when qualified. Single sends are answer-only.".into();
    Ok(())
}
pub struct Route {
    pub model: String,
    pub wire: String,
    pub guard: Option<PathBuf>,
    pub web: bool,
    pub one: bool,
    pub thinking: bool,
    identity: Value,
    guard_digest: Option<String>,
    url: String,
    mode: String,
}
impl Route {
    pub fn open(config: &Config, choice: &str) -> Result<Self> {
        let (mode, tag) = choice.split_once('|').unwrap_or(("agent", choice));
        let url = config.ollama_url.clone();
        let guard = config::ollama_guard(config);
        ensure!(
            matches!(mode, "agent" | "one" | "launch" | "web" | "network")
                && (mode == "network") == config.ollama_network,
            "Route changed. Select the model again"
        );
        ensure!(
            guard.is_none() || url == "http://127.0.0.1:11434" && !config.ollama_network,
            "The installed guard only targets the default local daemon"
        );
        ensure!(mode != "one" || guard.is_none(), "Guarded requests can only limit CLI launches");
        ensure!(mode != "launch" || guard.is_some(), "Guard no longer installed");
        let identity = if config.ollama_network { json!({"network":true}) } else { identity(&url, tag)? };
        Ok(Self {
            model: tag.into(),
            wire: if config.ollama_network { tag.into() } else { format!("{tag}:local") },
            guard_digest: guard.as_deref().map(asscode_mcp::qualify::digest).transpose()?,
            guard,
            web: mode == "web",
            one: limited(Some(choice)),
            thinking: identity["thinking"] == true,
            identity,
            url,
            mode: mode.into(),
        })
    }
    pub fn verify(&self) -> Result<()> {
        let c = Config::load()?;
        ensure!(
            self.guard == config::ollama_guard(&c)
                && self.guard_digest == self.guard.as_deref().map(asscode_mcp::qualify::digest).transpose()?
                && self.url == c.ollama_url
                && c.ollama_network == (self.mode == "network"),
            "Transport or guard changed"
        );
        if !c.ollama_network {
            ensure!(identity(&self.url, &self.model)? == self.identity, "Model identity changed. Result quarantined");
        }
        Ok(())
    }
    pub fn send(
        &self,
        dir: &Path,
        n: usize,
        send: impl FnOnce() -> Result<(String, Value), Stop>,
    ) -> Result<String, Stop> {
        self.verify().map_err(|e| Stop::Blocked(e.to_string()))?;
        let claim = if self.one { Some(turn(dir)?) } else { None };
        let record = |state: &str| json!({"policy":1,"provider":"ollama","model":self.model,"mode":self.mode,"route":if self.guard.is_some(){"guard"}else{"http"},"identity":self.identity,"round":n,"state":state,"requests":if self.guard.is_some(){Value::Null}else{json!(1)},"cli_launches":usize::from(self.guard.is_some())});
        let launch = || {
            write_private(
                &dir.join(format!("local-{n}.attempt.json")),
                record("attempted · outcome unknown").to_string().as_bytes(),
            )
            .map_err(std::io::Error::other)?;
            Ok(send())
        };
        let (value, usage) = if let Some(folder) = claim {
            dispatch::dispatch_once(&folder, launch).map_err(|e| {
                Stop::Blocked(format!(
                    "Single send already reserved or unavailable. Do not retry an uncertain outcome: {e}"
                ))
            })?
        } else {
            launch()?
        }?;
        self.verify()?;
        let mut receipt = record("completed");
        receipt["usage"] = usage;
        write_private(&dir.join(format!("local-{n}.complete.json")), receipt.to_string().as_bytes())?;
        Ok(value)
    }
}
fn turn(dir: &Path) -> Result<PathBuf> {
    if !dir.join("task").exists() {
        return Ok(dir.into());
    }
    let store = dir.parent().and_then(Path::parent).context("Missing task root")?;
    let mut path = store.to_owned();
    for key in ["single-sends".into(), fs::read_to_string(dir.join("task"))?, fs::read_to_string(dir.join("step"))?] {
        let name = key.trim();
        ensure!(!name.is_empty() && name != "." && name != ".." && !name.contains('/'), "Invalid logical turn");
        path.push(name);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        ensure!(path.symlink_metadata()?.is_dir(), "Invalid claim folder");
        fs::File::open(path.parent().unwrap())?.sync_all()?;
    }
    Ok(path)
}
/// Metadata alone never earns model credit. The optional challenge contains no workspace data.
pub fn diagnostic(tag: &str, test: bool) -> Result<Value> {
    ensure!(valid(tag), "Use a single installed model:tag");
    let config = Config::load()?;
    let route = Route::open(&config, tag)?;
    let guarded = route.guard.is_some();
    let mut report = json!({"identity":route.identity,"installed":true,"local_routing":true,"guarded":guarded,"schema_verified":false,"task_verified":false,"requests":0,"cli_launches":0});
    if test {
        use std::io::Read;
        let mut nonce = [0u8; 8];
        fs::File::open("/dev/urandom")?.read_exact(&mut nonce)?;
        let marker = format!("{:016x}", u64::from_le_bytes(nonce));
        let prompt = format!("Return only JSON with action answer and the exact answer {marker}");
        let schema=json!({"type":"object","properties":{"action":{"const":"answer"},"answer":{"type":"string","maxLength":40}},"required":["action","answer"],"additionalProperties":false}).to_string();
        let scratch = tempfile::tempdir()?;
        let started = std::time::Instant::now();
        let raw = route
            .send(scratch.path(), 1, || match &route.guard {
                Some(g) => crate::guard_round(g, tag, &prompt, &schema, scratch.path(), config.ollama_allow_cpu, 1)
                    .map(|s| (s, Value::Null)),
                None => Ok(http::ollama_generate(&route.url, &route.wire, &prompt, &schema, route.thinking)?),
            })
            .map_err(|e| match e {
                Stop::Blocked(s) => anyhow::anyhow!(s),
                Stop::Failed(e) => e,
            })?;
        ensure!(
            serde_json::from_str::<Value>(&raw)? == json!({"action":"answer","answer":marker}),
            "Synthetic schema or marker mismatch"
        );
        let receipt: Value = serde_json::from_slice(&fs::read(scratch.path().join("local-1.complete.json"))?)?;
        report["usage"] = receipt["usage"].clone();
        report["schema_verified"] = json!(true);
        report["elapsed_ms"] = json!(started.elapsed().as_millis());
        report["cli_launches"] = json!(usize::from(guarded));
        report["requests"] = if guarded { Value::Null } else { json!(1) };
    }
    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors() {
        assert!(valid("qwen3.5:4b"));
        for s in ["x", "x:cloud", "x:LOCAL", "a:7b-cloud", "a:b:local", "x/y::1"] {
            assert!(!valid(s))
        }
        for s in [
            "http://localhost:5",
            "http://192.168.1.1:1",
            "http://a@127.0.0.1:2",
            "http://127.0.0.1:4/a",
            "http://127.0.0.1:3?x",
        ] {
            assert!(http::origin(s).is_err())
        }
        assert!(http::origin("http://[::1]:11434").is_ok())
    }
}
