//! Finding things in the workspace: by text, by name, and through a language server.
use super::*;

pub fn clangd_available() -> bool {
    ["/usr/bin/clangd", "/usr/local/bin/clangd"].iter().any(|path| Path::new(path).is_file())
}

/// search_files: at most this many results per call, and never more than this many characters of output.
const SEARCH_LIMIT_MAX: usize = 500;

pub(crate) const SEARCH_OUTPUT_LIMIT: usize = 24_000;

const SEARCH_FILE_LIMIT: u64 = 2 * 1024 * 1024;

pub(crate) const BIG_WALK_LIMIT: usize = 3_000_000;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchArgs {
    #[schemars(description = "Regular expression to look for, line by line")]
    pub pattern: String,
    #[schemars(
        description = "Optional glob limiting the files searched, e.g. \"src/**/*.rs\". Build output, dependencies and caches (node_modules, Cargo target, venvs, Unreal Binaries/Intermediate/Saved/DerivedDataCache) are skipped unless the glob names them"
    )]
    pub glob: Option<String>,
    #[schemars(description = "At most this many matching lines, or files if files_only (default 100, up to 500)")]
    #[serde(default)]
    pub max_results: Option<usize>,
    #[schemars(description = "Skip this many matches first (to page through a long result)")]
    #[serde(default)]
    pub offset: Option<usize>,
    #[schemars(description = "Only list the matching files with their number of matching lines")]
    #[serde(default)]
    pub files_only: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FindArgs {
    #[schemars(
        description = "Glob relative to the workspace root, e.g. \"**/*.rs\". Build output, dependencies and caches are skipped unless the glob names them"
    )]
    pub glob: String,
    #[schemars(description = "Skip this many paths first (to page through a long result)")]
    #[serde(default)]
    pub offset: Option<usize>,
}

/// A glob over workspace-relative paths; absolute paths and ".." are refused.
pub(crate) fn compile_glob(pattern: &str) -> std::result::Result<globset::GlobMatcher, String> {
    if pattern.is_empty()
        || pattern.len() > 500
        || pattern.starts_with('/')
        || pattern.split('/').any(|part| part == "..")
    {
        return Err("give a workspace-relative glob without \"..\"".into());
    }
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|error| format!("invalid glob: {error}"))
}

/// File types that are never text (engine assets, media, archives, objects): skipped by search.
fn is_binary_name(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    matches!(
        extension.as_str(),
        "uasset"
            | "umap"
            | "ubulk"
            | "uexp"
            | "uptnl"
            | "upk"
            | "pak"
            | "utoc"
            | "ucas"
            | "ddc"
            | "png"
            | "jpg"
            | "jpeg"
            | "tga"
            | "exr"
            | "hdr"
            | "dds"
            | "psd"
            | "wav"
            | "ogg"
            | "mp3"
            | "flac"
            | "mp4"
            | "mov"
            | "fbx"
            | "obj"
            | "glb"
            | "gltf"
            | "blend"
            | "abc"
            | "usd"
            | "usdc"
            | "zip"
            | "7z"
            | "gz"
            | "xz"
            | "zst"
            | "tar"
            | "so"
            | "a"
            | "o"
            | "dll"
            | "exe"
            | "pdb"
            | "lib"
            | "dylib"
            | "bin"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "sqlite"
            | "db"
    )
}

/// Every regular file under `root` as (relative path, full path): symlinks are never followed, `.git` is skipped,
/// and the walk stops after a bounded number of entries.
pub(crate) fn walk_root(root: &Path) -> std::result::Result<Vec<(String, PathBuf)>, String> {
    {
        let mut files = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        let mut visited = 0usize;
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                visited += 1;
                if visited > BIG_WALK_LIMIT {
                    return Err(format!("the workspace has more than {BIG_WALK_LIMIT} entries"));
                }
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    if entry.file_name() != ".git" {
                        pending.push(path);
                    }
                } else if kind.is_file()
                    && let Ok(relative) = path.strip_prefix(root)
                    && let Some(relative) = relative.to_str()
                {
                    files.push((relative.to_owned(), path));
                }
            }
        }
        Ok(files)
    }
}

#[derive(Debug, Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct LspArgs {
    pub(crate) path: String,
    pub(crate) operation: String,
    #[serde(default)]
    pub(crate) line: u32,
    #[serde(default)]
    pub(crate) character: u32,
}

impl AssCodeTools {
    /// A fresh parallel walk. Only a name-only query may include secret-looking paths in the owner's softer mode.
    fn walk_matching(
        &self,
        glob: Option<&str>,
        names_only: bool,
        keep: impl Fn(&str) -> bool + Sync,
    ) -> std::result::Result<Vec<(String, PathBuf)>, String> {
        let ws = self.workspace();
        // Build output and caches only when the glob asks for them by name.
        let skip_build = !glob.is_some_and(|glob| {
            scan::BUILD_FOLDER_NAMES.iter().any(|name| glob.contains(name)) || glob.contains("target")
        });
        let view = self.view();
        let scanned = view.scan_folders_with(true, skip_build)?;
        // Only the scan's flagged names and the policy's explicit paths need the full check. Don't open the
        // settings file in the per-entry loop (some engine checkouts contain millions of files).
        let secret: std::collections::HashSet<&PathBuf> = scanned.secret_files.iter().collect();
        let policy_hidden = !view.profile.hidden.is_empty();
        let strict = self.strict_view();
        let filter = if names_only { &view } else { &strict };
        let mut files: Vec<(String, PathBuf)> = scanned
            .files
            .par_iter()
            .filter_map(|relative| {
                let text = relative.to_str()?;
                if !keep(text) || ((policy_hidden || secret.contains(relative)) && filter.hidden(relative)) {
                    return None;
                }
                Some((text.to_owned(), ws.join(relative)))
            })
            .collect();
        files.par_sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }
}

#[tool_router(router = search_tools, vis = "pub(crate)")]
impl AssCodeTools {
    #[tool(
        description = "Query rust-analyzer (Rust) or clangd (C/C++ source and headers) in the sandbox. operation is diagnostics, definition or references in the open translation unit. Give zero-based line and UTF-16 character."
    )]
    pub(crate) fn lsp(&self, Parameters(args): Parameters<LspArgs>) -> Result<CallToolResult, McpError> {
        let result = (|| -> std::result::Result<String, String> {
            let relative = self.relative(&args.path)?;
            self.readable_file(&relative)?;
            if !matches!(args.operation.as_str(), "diagnostics" | "definition" | "references") {
                return Err("expected a visible source and diagnostics, definition or references".into());
            }
            let server = match relative.extension().and_then(|ext| ext.to_str()) {
                Some("rs") if Path::new("/usr/bin/rust-analyzer").is_file() => "rust-analyzer",
                Some("rs") => return Err("rust-analyzer is not installed".into()),
                Some("c" | "C" | "cpp" | "cc" | "cxx" | "h" | "H" | "hpp" | "hh" | "hxx" | "inl" | "ipp") => {
                    if !clangd_available() {
                        return Err("clangd is not installed".into());
                    }
                    "clangd"
                }
                _ => return Err("expected a Rust, C or C++ source or header".into()),
            };
            let quote = |v: &str| format!("'{}'", v.replace('\'', "'\\''"));
            let command =
                format!("/usr/bin/python3 -I -c {} {}", quote(include_str!("lsp.py")), quote(&json!(args).to_string()));
            let tmp =
                tempfile::tempdir_in(self.state.undo.parent().ok_or("no job folder")?).map_err(|e| e.to_string())?;
            // Diagnostics may quote other files in the project. LSP is a file tool, not a Bash command.
            let mut settings = asscode_store::settings::load(&self.state.store);
            settings.soft_secrets = false;
            let plan = self.plan_with_settings(tmp.path(), &settings)?;
            let out = plan.run(&command, Duration::from_secs(90), None).map_err(|e| e.to_string())?;
            if out.timed_out || out.code != Some(0) || out.output_truncated {
                return Err(format!(
                    "{server} request failed (timeout {}, exit {:?}, truncated {}): {}",
                    out.timed_out, out.code, out.output_truncated, out.stderr
                ));
            }
            serde_json::from_str::<Value>(&out.stdout).map_err(|e| e.to_string())?;
            Ok(out.stdout)
        })();
        self.finish("lsp", json!({"operation":args.operation}), result)
    }

    #[tool(
        description = "Search text with a Rust regex. Returns path:line: text, or exact counts per file with files_only. Offset and max_results count files in that mode, lines otherwise (100 by default, up to 500)."
    )]
    pub(crate) fn search_files(&self, Parameters(args): Parameters<SearchArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"pattern": args.pattern, "glob": args.glob});
        let result = (|| -> std::result::Result<String, String> {
            if args.pattern.is_empty() || args.pattern.len() > 1000 {
                return Err("give a pattern of 1 to 1000 characters".into());
            }
            let regex = regex::RegexBuilder::new(&args.pattern)
                .size_limit(1 << 20)
                .build()
                .map_err(|error| format!("invalid regular expression: {error}"))?;
            let filter = args.glob.as_deref().map(compile_glob).transpose()?;
            // Without an explicit glob, build output and binary assets are not searched.
            let build = self.sandbox_only();
            let candidates: Vec<(String, PathBuf)> =
                self.walk_matching(args.glob.as_deref(), false, |relative| match &filter {
                    Some(glob) => glob.is_match(relative),
                    None => !build.iter().any(|glob| glob.is_match(relative)) && !is_binary_name(relative),
                })?;
            // Every core searches; each file is checked as a whole first (the regex engine's literal prefilter
            // rejects most files without looking at lines), and only matching files are split into lines. Files go in
            // path-ordered chunks, so the first N matches (and so every page) are the same on every call.
            let max = args.max_results.unwrap_or(100).clamp(1, SEARCH_LIMIT_MAX);
            let offset = args.offset.unwrap_or(0);
            let wanted = offset.checked_add(max + 1).ok_or("offset too large")?;
            let mut hits: Vec<(String, Vec<String>)> = Vec::new();
            let mut matched = 0usize;
            for chunk in candidates.chunks(2048) {
                let mut found: Vec<(String, Vec<String>)> = chunk
                    .par_iter()
                    .filter_map(|(relative, path)| {
                        let mut file = OpenOptions::new()
                            .read(true)
                            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                            .open(path)
                            .ok()?;
                        // Checked on the opened file, so it cannot be swapped between the check and the read.
                        let meta = file.metadata().ok()?;
                        if !meta.is_file() || meta.len() > SEARCH_FILE_LIMIT {
                            return None;
                        }
                        let mut bytes = Vec::with_capacity(meta.len() as usize);
                        file.read_to_end(&mut bytes).ok()?;
                        if memchr::memchr(0, &bytes).is_some() {
                            return None; // binary
                        }
                        let text = std::str::from_utf8(&bytes).ok()?;
                        // Anchors and word boundaries are evaluated per line. A
                        // whole-file prefilter can miss e.g. ^target$ in the middle.
                        if !args.pattern.contains(['^', '$', '\\']) && !regex.is_match(text) {
                            return None;
                        }
                        if args.files_only {
                            let n = text.lines().filter(|line| regex.is_match(line)).count();
                            return (n != 0).then(|| {
                                let count = format!("{relative} ({n} matching line{})", if n == 1 { "" } else { "s" });
                                (relative.clone(), vec![count])
                            });
                        }
                        let lines: Vec<String> = text
                            .lines()
                            .enumerate()
                            .filter(|(_, line)| regex.is_match(line))
                            .take(wanted)
                            .map(|(number, line)| {
                                format!("{relative}:{}: {}", number + 1, line.chars().take(300).collect::<String>())
                            })
                            .collect();
                        (!lines.is_empty()).then(|| (relative.clone(), lines))
                    })
                    .collect();
                found.sort_by(|a, b| a.0.cmp(&b.0));
                matched += found.iter().map(|(_, lines)| lines.len()).sum::<usize>();
                hits.extend(found);
                if matched >= wanted {
                    break;
                }
            }
            if hits.is_empty() {
                return Ok("no matches".into());
            }
            let more = matched >= wanted;
            let entries: Vec<_> = hits.into_iter().flat_map(|(_, lines)| lines).skip(offset).take(max).collect();
            // Never more than SEARCH_OUTPUT_LIMIT characters: long results come back in pages, not as one huge answer.
            let mut text = String::new();
            let mut shown = 0;
            for entry in &entries {
                if text.len() + entry.len() + 1 > SEARCH_OUTPUT_LIMIT {
                    break;
                }
                text.push_str(entry);
                text.push('\n');
                shown += 1;
            }
            if entries.is_empty() {
                return Ok(format!("no matches after offset {offset}"));
            }
            if more || shown < entries.len() {
                text.push_str(&format!(
                    "[more matches: continue with offset={}; or narrow the pattern or glob{}]",
                    offset + shown,
                    if args.files_only { "" } else { ", or use files_only" }
                ));
            }
            Ok(text.trim_end().to_owned())
        })();
        self.finish("search_files", log, result)
    }

    #[tool(
        description = "Find files in the workspace whose path matches a glob, e.g. \"**/*.rs\" or \"docs/*.md\". Returns at most 500 paths."
    )]
    pub(crate) fn find_files(&self, Parameters(args): Parameters<FindArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"glob": args.glob});
        let result = (|| -> std::result::Result<String, String> {
            let glob = compile_glob(&args.glob)?;
            let mut found: Vec<String> = self
                .walk_matching(Some(&args.glob), true, |relative| glob.is_match(relative))?
                .into_iter()
                .map(|(relative, _)| relative)
                .collect();
            found.sort();
            let total = found.len();
            if total == 0 {
                return Ok("no files match".into());
            }
            let offset = args.offset.unwrap_or(0).min(total);
            let page: Vec<String> = found.into_iter().skip(offset).take(LIST_LIMIT).collect();
            let mut text = page.join("\n");
            let shown_to = offset + page.len();
            if shown_to < total {
                text.push_str(&format!(
                    "\n[{} of {total} shown; more with offset={shown_to}, or narrow the glob]",
                    page.len()
                ));
            }
            Ok(text)
        })();
        self.finish("find_files", log, result)
    }
}

#[cfg(test)]
mod search_timing {
    use super::*;
    use crate::qualify::text as text_of;

    /// Times search_files and find_files on the folder in $ASSCODE_SCAN (manual check of a real folder).
    #[test]
    #[ignore = "manual: searches the folder named in ASSCODE_SCAN"]
    fn time_real_search() {
        let Some(root) = std::env::var_os("ASSCODE_SCAN").map(PathBuf::from) else { return };
        let dir = tempfile::tempdir().unwrap();
        let policy = dir.path().join("policy.toml");
        fs::write(&policy, format!("version = 1\nworkspace = {root:?}\nprotected = []\n[commands]\n")).unwrap();
        let config = JobConfig {
            local: false,
            policy,
            store: dir.path().to_path_buf(),
            audit: dir.path().join("audit.jsonl"),
            tools: TOOLS.iter().map(|tool| tool.to_string()).collect(),
            record: None,
        };
        let tools = AssCodeTools::open(&config, &config.tools).unwrap();
        for (pattern, glob) in [("AssCode", None), ("fn main", Some("**/*.rs")), ("zzqx-never-there", None)] {
            let started = std::time::Instant::now();
            let result = tools
                .search_files(Parameters(SearchArgs {
                    pattern: pattern.into(),
                    glob: glob.map(String::from),
                    max_results: None,
                    offset: None,
                    files_only: false,
                }))
                .unwrap();
            let text = text_of(&result);
            println!(
                "SEARCH {pattern:?} glob={glob:?}: {:?}, {} result lines",
                started.elapsed(),
                text.lines().count()
            );
        }
        let started = std::time::Instant::now();
        let result = tools.find_files(Parameters(FindArgs { glob: "**/*.uproject".into(), offset: None })).unwrap();
        println!("FIND **/*.uproject: {:?}, {} paths", started.elapsed(), text_of(&result).lines().count());
    }
}
