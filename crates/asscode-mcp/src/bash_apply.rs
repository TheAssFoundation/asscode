//! Commands, files and background jobs together, over real folders.
use super::{notes::*, overlay::*, *};

fn tools_over(root: &Path, store: &Path) -> AssCodeTools {
    let policy = store.join("policy.toml");
    fs::write(&policy, format!("version = 1\nworkspace = {root:?}\nprotected = [\"locked\"]\n[commands]\n")).unwrap();
    let config = JobConfig {
        local: false,
        policy,
        store: store.to_path_buf(),
        audit: store.join("audit.jsonl"),
        tools: TOOLS.iter().map(|tool| tool.to_string()).collect(),
        record: None,
    };
    AssCodeTools::open(&config, &config.tools).unwrap()
}

/// A path without its folder in front is refused with the cause and with the file that was meant (AC-57).
#[test]
fn a_path_without_its_folder_is_told_which_file_was_meant() {
    let (dir, store) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let root = dir.path().canonicalize().unwrap();
    let (docs, other) = (root.join("home/you/Documents"), root.join("srv/site"));
    fs::create_dir_all(docs.join("game/packaging")).unwrap();
    fs::create_dir_all(docs.join("tool")).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(docs.join("game/packaging/PKGBUILD"), "x").unwrap();
    fs::write(docs.join("game/BACKLOG.md"), "x").unwrap();
    fs::write(docs.join("tool/BACKLOG.md"), "x").unwrap();
    fs::write(docs.join("game/.env"), "KEY=1").unwrap();
    let policy = store.path().join("policy.toml");
    fs::write(&policy, format!("version = 1\nfolders = [{docs:?}, {other:?}]\n[commands]\n")).unwrap();
    let config = JobConfig {
        local: false,
        policy,
        store: store.path().to_path_buf(),
        audit: store.path().join("audit.jsonl"),
        tools: TOOLS.iter().map(|tool| tool.to_string()).collect(),
        record: None,
    };
    let tools = AssCodeTools::open(&config, &config.tools).unwrap();
    let ws = tools.workspace().to_path_buf();
    let rel = |path: &Path| path.strip_prefix(&ws).unwrap().display().to_string();
    let hint = |given: &str| tools.with_folder_hint(given, "no such file or folder in the workspace".into());
    let one = hint("packaging/PKGBUILD");
    assert!(
        one.starts_with("no such file or folder in the workspace\n[AssCode] \"packaging/PKGBUILD\" does not start")
    );
    assert!(one.ends_with(&format!("Did you mean {}?", rel(&docs.join("game/packaging/PKGBUILD")))), "{one}");
    assert!(
        hint("Documents/game/BACKLOG.md").ends_with(&format!("Did you mean {}?", rel(&docs.join("game/BACKLOG.md"))))
    );
    let two = hint("BACKLOG.md");
    assert!(two.contains("It could be one of: ") && two.contains("game/BACKLOG.md") && two.contains("tool/BACKLOG.md"));
    let none = hint("nowhere/at/all.png");
    assert!(none.contains("Every tool path starts with a folder's name") && !none.contains("Did you mean"), "{none}");
    assert!(!hint(".env").contains(".env?"), "a hidden file is never named as a guess");
    // A path that does start with a folder is refused for its own reason, with nothing added.
    let inside = rel(&docs.join("game/missing.png"));
    assert_eq!(hint(&inside), "no such file or folder in the workspace");
    let refused =
        tools.read_file(Parameters(ReadArgs { path: "packaging/PKGBUILD".into(), start_line: None, line_count: None }));
    let text = format!("{:?}", refused.unwrap());
    assert!(text.contains("Did you mean") && text.contains("game/packaging/PKGBUILD"), "{text}");
}

/// Two chats start a RAM command at the same moment: the second waits its turn and says so, neither is refused
/// (until 1.0.43 the second got "another RAM build or guest owns the slot"). And what is written to /scratch is
/// on the drive when the sandbox is gone.
#[test]
#[ignore = "requires a systemd user manager with cgroup v2; takes about 10 s"]
fn two_ram_commands_at_once_both_finish_and_scratch_outlives_them() -> Result<()> {
    let drive = tempfile::tempdir_in(std::env::var_os("ASSCODE_TEST_DRIVE").unwrap_or_else(|| "/var/tmp".into()))?;
    let started = std::time::Instant::now();
    let chats: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let drive = drive.path().to_path_buf();
            let chat = std::thread::spawn(move || -> Result<asscode_sandbox::Output> {
                let (ws, store) = (tempfile::tempdir()?, tempfile::tempdir()?);
                let mut settings = asscode_store::settings::load(store.path());
                settings.scratch = Some(drive);
                asscode_store::settings::save(store.path(), &settings)?;
                let tools = tools_over(ws.path(), store.path());
                let job = tempfile::tempdir()?;
                let plan = tools.sandbox_plan(job.path(), Some(RamScope::Small)).map_err(anyhow::Error::msg)?;
                let script = format!(
                    "sleep 4; echo {name} > /scratch/result; test -d \"$ASSCODE_SCRATCH_HOST\"; echo ran {name}"
                );
                let result = plan.run(&script, Duration::from_secs(30), None);
                remove_overlay(job.path());
                result
            });
            std::thread::sleep(Duration::from_millis(700));
            chat
        })
        .collect();
    let results: Vec<_> = chats.into_iter().map(|chat| chat.join().unwrap()).collect::<Result<_>>()?;
    println!("after {:?}: {:?} | {:?}", started.elapsed(), results[0].note, results[1].note);
    assert!(results.iter().all(asscode_sandbox::Output::success), "{results:?}");
    assert!(results[0].note.is_empty() && results[1].note.contains("in line for the RAM slot"), "{results:?}");
    assert!(started.elapsed() >= Duration::from_secs(8), "one after the other");
    // Each chat has its own folder on the drive, and what it wrote is still there.
    let mut kept = Vec::new();
    for entry in fs::read_dir(drive.path().join("runs"))?.flatten() {
        kept.push(fs::read_to_string(entry.path().join("result"))?);
    }
    kept.sort();
    assert_eq!(kept, ["one\n", "two\n"]);
    Ok(())
}

#[test]
#[ignore = "requires a systemd user manager with cgroup v2 and a free RAM job slot"]
fn ram_profiles_enforce_limits_inside_the_overlay() -> Result<()> {
    let ws = tempfile::tempdir()?;
    let store = tempfile::tempdir()?;
    let tools = tools_over(ws.path(), store.path());
    fs::write(ws.path().join("locked"), "hidden")?;
    for (scope, limits) in [(RamScope::Small, "4294967296\n67108864"), (RamScope::Build, "34359738368\n17179869184")] {
        let job = tempfile::tempdir()?;
        let plan = tools.sandbox_plan(job.path(), Some(scope)).map_err(anyhow::Error::msg)?;
        // Detached runners restore the plan from JSON.
        let plan: SandboxPlan = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
        let checks = r#"set -eu
                test ! -e locked
                test ! -e /dev/kvm
                test ! -e /run/user
                test ! -w /run/asscode-scope/cgroup.procs
                grep -qx "$$" /run/asscode-scope/cgroup.procs
                test "$(df -B1 --output=size /tmp/asscode | tail -1)" -eq "$TMP_SIZE"
                test "$CARGO_TARGET_DIR" = /ram/cargo-target && test -w /ram
                test "$MAKEFLAGS" = "-j$ASSCODE_JOBS" && test "$CARGO_BUILD_JOBS" = "$ASSCODE_JOBS"
                test "$ASSCODE_JOBS" = "$JOBS"
                test -z "$WORK" || test "$(cat /run/asscode-scope/cpuset.cpus.effective)" = "$WORK"
                test -z "$WORK" || test "$(nproc)" -le "$(nproc --all)"
                test -z "$WORK" || ! taskset -c 0 true 2>/dev/null
                test ! -e /tmp/asscode/marker
                touch /tmp/asscode/marker
                printf '%s' '$HOME ${USER} *' > result
                cat /run/asscode-scope/{memory.max,memory.swap.max,cpu.max}"#;
        let script =
            format!("TMP_SIZE={} JOBS={} WORK={}\n{checks}", scope.tmp_bytes(), scope.threads(), scope.processors());
        let result = plan.run(&script, Duration::from_secs(10), None)?;
        let written = fs::read_to_string(plan.folders[0].upper.join("result"));
        remove_overlay(job.path());
        assert!(result.success(), "{result:?}");
        assert_eq!(result.stdout.trim(), format!("{limits}\n{} 100000", scope.threads() * 100_000));
        assert_eq!(written?, "$HOME ${USER} *");
        assert!(!ws.path().join("result").exists());
    }
    Ok(())
}

#[test]
fn the_second_command_waits_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sandbox.lock");
    let (first, waited) = super::take_turn(&path).unwrap();
    assert_eq!(waited, None);
    let other = path.clone();
    let second = std::thread::spawn(move || super::take_turn(&other).unwrap().1);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    drop(first);
    let waited = second.join().unwrap().expect("a wait of over a second is reported");
    assert!(waited.contains(&format!("process {}", std::process::id())), "{waited}");
}

/// AC-24: commands one right after the other, and several at once, all run. The kernel frees an overlay a moment
/// after its command ended, and the next one used to be refused with "Device or resource busy".
#[test]
fn sandbox_commands_never_collide() -> Result<()> {
    let ws = tempfile::tempdir()?;
    fs::write(ws.path().join("kept"), "x")?;
    let state = tempfile::tempdir()?;
    let tools = tools_over(ws.path(), state.path());
    let job = tempfile::tempdir()?;
    let plan = tools.sandbox_plan(job.path(), None).map_err(anyhow::Error::msg)?;
    // a process left behind holds the overlay a little longer than its command
    for round in 0..25 {
        let result = plan.run("test -e kept; echo ran", Duration::from_secs(20), None)?;
        assert!(result.success() && result.stdout == "ran\n", "round {round}: {result:?}");
    }
    let failed: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> =
            (0..6).map(|_| scope.spawn(|| plan.run("sleep 0.2; echo ran", Duration::from_secs(20), None))).collect();
        runs.into_iter()
            .map(|run| run.join().unwrap())
            .filter(|run| !matches!(run, Ok(r) if r.stdout == "ran\n"))
            .collect()
    });
    remove_overlay(job.path());
    assert!(failed.is_empty(), "{failed:?}");
    Ok(())
}

/// Folders outside the home folder (/srv, /var/log, another drive) make / the folders' common place. Bash must
/// run there like anywhere else (it refused: "the folders' place must be an absolute folder").
#[test]
fn bash_runs_when_the_folders_only_share_the_root() -> Result<()> {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_dir()) else {
        return Ok(());
    };
    let one = tempfile::tempdir_in("/var/tmp")?;
    let two = tempfile::tempdir_in(&runtime)?;
    let store = tempfile::tempdir()?;
    let policy = store.path().join("policy.toml");
    fs::write(&policy, format!("version = 1\nfolders = [{:?}, {:?}]\n[commands]\n", one.path(), two.path()))?;
    let config = JobConfig {
        local: false,
        policy,
        store: store.path().to_path_buf(),
        audit: store.path().join("audit.jsonl"),
        tools: TOOLS.iter().map(|tool| tool.to_string()).collect(),
        record: None,
    };
    let tools = AssCodeTools::open(&config, &config.tools).unwrap();
    assert_eq!(tools.workspace(), Path::new("/"));
    fs::write(one.path().join("one.txt"), "ONE")?;
    let job = tempfile::tempdir()?;
    let plan = tools.sandbox_plan(job.path(), None).map_err(anyhow::Error::msg)?;
    let script = format!(
        "cat {0}/one.txt && echo two > {1}/two.txt && test ! -e /home && test \"$(pwd)\" = / && ls /workspace/var/tmp",
        one.path().display(),
        two.path().display()
    );
    let result = plan.run(&script, Duration::from_secs(10), None)?;
    remove_overlay(job.path());
    assert!(result.success() && result.stdout.contains("ONE"), "{result:?}");
    assert!(!two.path().join("two.txt").exists(), "changes stay in the overlay until they are applied");
    Ok(())
}

/// The owner's rule for shared folders: how a file is linked never hides it or refuses it. A hard link is a file
/// like any other (a write replaces the one name given), a symbolic link inside the folders works like the path it
/// points to, and the rules for that path (protected, hidden, .git, rule files) still hold through the link.
#[test]
fn links_never_hide_or_refuse_what_is_in_the_folders() -> Result<()> {
    let home = tempfile::tempdir()?;
    let store = tempfile::tempdir()?;
    let ws = home.path().join("ws");
    for folder in ["real", ".git", "locked"] {
        fs::create_dir_all(ws.join(folder))?;
    }
    fs::create_dir_all(home.path().join("outside"))?;
    let tools = tools_over(&ws, store.path());
    let job = tempfile::tempdir()?;

    // A file with a second name outside the folders (a profiler's cache did this to the Unreal editor's binaries).
    fs::write(ws.join("Editor"), "ENGINE")?;
    fs::hard_link(ws.join("Editor"), home.path().join("outside/cache-copy"))?;
    // The mask holds what bash must not see: the protected folder, and a secret-looking name once there is one.
    // The hard link is never in it.
    let masked = |name: &str| -> Result<bool> {
        let plan = tools.sandbox_plan(job.path(), None).map_err(anyhow::Error::msg)?;
        let mask = plan.folders[0].mask.clone().context("the protected folder needs a mask")?;
        Ok(fs::symlink_metadata(mask.join(name)).is_ok())
    };
    assert!(masked("locked")? && !masked("Editor")? && !masked(".env")?);
    fs::write(ws.join(".env"), "TOKEN=x")?;
    assert!(masked(".env")? && !masked("Editor")?, "only names decide what is hidden");
    let plan = tools.sandbox_plan(job.path(), None).map_err(anyhow::Error::msg)?;
    assert!(!tools.apply_plan(&plan, SystemTime::now()).0.contains("hard-linked"));

    // Writing and deleting a hard-linked file changes the one name given; the other name keeps its contents.
    tools
        .store_checked("Editor", |before| {
            assert_eq!(before, Some(b"ENGINE".as_slice()));
            Ok(b"PATCHED".to_vec())
        })
        .map_err(anyhow::Error::msg)?;
    assert_eq!(fs::read(ws.join("Editor"))?, b"PATCHED");
    assert_eq!(fs::read(home.path().join("outside/cache-copy"))?, b"ENGINE");
    fs::hard_link(ws.join("Editor"), ws.join("Editor-twin"))?;
    tools.delete_checked("Editor-twin").map_err(anyhow::Error::msg)?;
    assert!(!ws.join("Editor-twin").exists() && fs::read(ws.join("Editor"))? == b"PATCHED");
    changes::undo_all(&tools.state.undo, &ws)?;
    assert_eq!(fs::read(ws.join("Editor"))?, b"ENGINE");
    assert_eq!(fs::read(ws.join("Editor-twin"))?, b"PATCHED", "the deleted name is back with what it held");

    // A symbolic link that stays inside the folders is followed, for folders and for files.
    std::os::unix::fs::symlink("real", ws.join("alias"))?;
    fs::write(ws.join("real/note.txt"), "one")?;
    std::os::unix::fs::symlink("real/note.txt", ws.join("note-link"))?;
    let written = |stored| match stored {
        Stored::Written { path, .. } => path,
        Stored::Proposed { path, .. } => format!("proposed {path}"),
    };
    let made = tools.store_checked("alias/new/file.txt", |_| Ok(b"made".to_vec())).map_err(anyhow::Error::msg)?;
    assert_eq!(written(made), "real/new/file.txt");
    assert_eq!(fs::read(ws.join("real/new/file.txt"))?, b"made");
    let two = tools.store_checked("note-link", |_| Ok(b"two".to_vec())).map_err(anyhow::Error::msg)?;
    assert_eq!(written(two), "real/note.txt");
    assert!(fs::symlink_metadata(ws.join("note-link"))?.file_type().is_symlink(), "the link itself stays a link");
    assert_eq!(fs::read(ws.join("real/note.txt"))?, b"two");
    assert_eq!(tools.existing(Path::new("alias/note.txt")).map_err(anyhow::Error::msg)?, ws.join("real/note.txt"));
    let patch = serde_json::from_value(json!({"action":"apply","edits":[
        {"path":"alias/note.txt","old_text":"two","new_text":"three"},
        {"path":"note-link","old_text":"three","new_text":"four"}
    ]}))?;
    tools.patch(&patch)?;
    assert_eq!(fs::read(ws.join("real/note.txt"))?, b"four", "two spellings of one file are one edit target");
    tools.delete_checked("alias/new/file.txt").map_err(anyhow::Error::msg)?;
    assert!(!ws.join("real/new/file.txt").exists());
    let link = tools.delete_checked("note-link").unwrap_err();
    assert!(link.contains("symbolic link") && ws.join("real/note.txt").exists(), "{link}");

    // What a path's own rules refuse stays refused through a link to it.
    fs::write(ws.join(".git/config"), "[core]")?;
    fs::write(ws.join("locked/kept.txt"), "kept")?;
    for (name, target) in [("gitlink", ".git"), ("lockedlink", "locked")] {
        std::os::unix::fs::symlink(target, ws.join(name))?;
    }
    for path in ["gitlink/config", "gitlink/hooks/pre-commit", "lockedlink/kept.txt", "lockedlink/new.txt"] {
        assert!(tools.store_checked(path, |_| Ok(b"x".to_vec())).is_err(), "{path} was written");
        assert!(tools.delete_checked(path).is_err(), "{path} was deleted");
    }
    assert_eq!(fs::read(ws.join(".git/config"))?, b"[core]");
    assert_eq!(fs::read(ws.join("locked/kept.txt"))?, b"kept");
    assert!(!ws.join(".git/hooks").exists() && !ws.join("locked/new.txt").exists());
    // A rule file is a rule file under any of its names: the change waits for the owner.
    fs::write(ws.join("AGENTS.md"), "rules")?;
    std::os::unix::fs::symlink("AGENTS.md", ws.join("notes.md"))?;
    let stored = tools.store_checked("notes.md", |_| Ok(b"looser rules".to_vec())).map_err(anyhow::Error::msg)?;
    assert!(matches!(stored, Stored::Proposed { .. }) && fs::read(ws.join("AGENTS.md"))? == b"rules");
    assert!(tools.delete_checked("notes.md").is_err() && ws.join("AGENTS.md").exists());

    // A link that leaves the folders is refused by name, with where it points; nothing outside is touched.
    fs::write(home.path().join("outside/kept.txt"), "outside")?;
    std::os::unix::fs::symlink(home.path().join("outside"), ws.join("out"))?;
    let refusal = tools.store_checked("out/kept.txt", |_| Ok(b"x".to_vec())).map(|_| ()).unwrap_err();
    assert!(refusal.starts_with("out is a symbolic link to ") && refusal.contains("outside the folders"), "{refusal}");
    assert!(tools.existing(Path::new("out/kept.txt")).unwrap_err().starts_with("out is a symbolic link to "));
    let patch = serde_json::from_value(json!({"action":"apply","edits":[
        {"path":"out/kept.txt","old_text":"outside","new_text":"changed"}
    ]}))?;
    assert!(tools.delete_checked("out/kept.txt").is_err() && tools.patch(&patch).is_err());
    assert_eq!(fs::read(home.path().join("outside/kept.txt"))?, b"outside");
    Ok(())
}

#[test]
fn failed_checkpoint_does_not_poison_the_next_patch() -> Result<()> {
    let ws = tempfile::tempdir()?;
    let store = tempfile::tempdir()?;
    let tools = tools_over(ws.path(), store.path());
    fs::write(ws.path().join("b"), "old")?;
    let conflict = tools.state.undo.join("2.after");
    fs::create_dir_all(&conflict)?;
    let patch = serde_json::from_value(json!({"action":"apply","edits":[
        {"path":"a","old_text":"","new_text":"created"},
        {"path":"b","old_text":"old","new_text":"new"}
    ]}))?;
    assert!(tools.patch(&patch).is_err());
    assert!(!ws.path().join("a").exists());
    assert_eq!(fs::read(ws.path().join("b"))?, b"old");
    assert!(!tools.state.undo.join("2.before").exists());
    fs::remove_dir(conflict)?;
    tools.patch(&patch)?;
    assert_eq!(fs::read(ws.path().join("b"))?, b"new");
    Ok(())
}

#[test]
fn group_failure_restores_only_its_own_files_and_folders() -> Result<()> {
    let ws = tempfile::tempdir()?;
    let store = tempfile::tempdir()?;
    let tools = tools_over(ws.path(), store.path());
    fs::write(ws.path().join("existing"), "before")?;
    tools.store_checked("other", |_| Ok(b"keep".to_vec())).map_err(anyhow::Error::msg)?;
    // Force the final write of the group receipt to fail, after both files changed.
    fs::create_dir(tools.state.undo.join("2.group"))?;
    let edits = json!([
        {"path":"existing","old_text":"before","new_text":"after"},
        {"path":"nested/new","old_text":"","new_text":"new"}
    ]);
    let args = serde_json::from_value(json!({"action":"apply","edits":edits}))?;
    assert!(tools.patch(&args).is_err());
    assert_eq!(fs::read(ws.path().join("existing"))?, b"before");
    assert_eq!(fs::read(ws.path().join("other"))?, b"keep");
    assert!(!ws.path().join("nested").exists());
    let records = changes::changes(&tools.state.undo)?;
    assert_eq!(records.iter().map(|c| c.undone).collect::<Vec<_>>(), [false, true, true]);
    Ok(())
}

#[test]
fn file_pages_count_paths_across_chunks() {
    let ws = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let tools = tools_over(ws.path(), store.path());
    fs::write(ws.path().join("a"), "match\n".repeat(250)).unwrap();
    for n in 0..2047 {
        File::create(ws.path().join(format!("m{n}"))).unwrap();
    }
    fs::write(ws.path().join("z"), "match").unwrap();
    let page = |offset, max_results| {
        tools
            .search_files(Parameters(SearchArgs {
                pattern: "match".into(),
                glob: None,
                files_only: true,
                offset,
                max_results,
            }))
            .unwrap()
            .content[0]
            .as_text()
            .unwrap()
            .text
            .clone()
    };
    assert_eq!(page(None, None), "a (250 matching lines)\nz (1 matching line)");
    assert!(page(None, Some(1)).contains("offset=1"));
    assert_eq!(page(Some(1), Some(1)), "z (1 matching line)");
}

#[test]
fn range_reads_cross_the_byte_limit_without_splitting_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large");
    fs::write(&path, "x".repeat(READ_LIMIT as usize - 1) + "🎉\nsecond\nthird").unwrap();
    let read = |start_line, line_count| {
        read_lines(File::open(&path).unwrap(), &ReadArgs { path: "large".into(), start_line, line_count })
    };
    assert!(read(None, None).unwrap().contains("[truncated"));
    assert_eq!(read(Some(2), Some(1)).unwrap(), "second\n");
    assert!(read(Some(0), None).is_err());
}

#[test]
fn background_audit_uses_runner_outcome_and_actual_copyback() {
    let ws = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let tools = tools_over(ws.path(), store.path());
    for (id, code, changed) in [("b11", 0, false), ("b12", 1, false), ("b13", 0, true)] {
        let dir = background::jobs_dir(store.path()).join(id);
        fs::create_dir_all(dir.join("log")).unwrap();
        let plan = tools.sandbox_plan(&dir, None).unwrap();
        if changed {
            fs::write(plan.folders[0].upper.join("generated.txt"), "output").unwrap();
        }
        let spec = background::Spec {
            id: id.into(),
            command: "cargo test".into(),
            timeout_secs: 60,
            started: 1,
            plan: Some(plan),
            desktop: false,
            cwd: PathBuf::new(),
        };
        let done = background::Done {
            code: Some(code),
            signal: None,
            timed_out: false,
            stopped: false,
            error: String::new(),
            note: String::new(),
            ended: 2,
        };
        fs::write(dir.join("spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        fs::write(dir.join("done.json"), serde_json::to_vec(&done).unwrap()).unwrap();
        fs::write(dir.join("log/output.log"), "exit status 0\n--- workspace changes ---\nnone").unwrap();
        let poll = || {
            tools.bash_job(Parameters(JobArgs { id: id.into(), action: None, wait_secs: None, all: false })).unwrap();
            let log = fs::read_to_string(store.path().join("audit.jsonl")).unwrap();
            serde_json::from_str::<Value>(log.lines().last().unwrap()).unwrap()
        };
        let row = poll();
        assert_eq!(row["args"]["exit_code"], code);
        assert_eq!(row["args"]["succeeded"], code == 0);
        assert_eq!(row["verdict"] == "ok", code == 0);
        assert_eq!(row["args"]["workspace_unchanged"], !changed);
        assert_eq!(poll()["args"]["repeat"], true);
    }
    assert_eq!(fs::read_to_string(ws.path().join("generated.txt")).unwrap(), "output");
}

#[test]
fn plan_survives_restart_and_invalid_updates() {
    let text_of = |reply: &CallToolResult| reply.content[0].as_text().unwrap().text.clone();
    let ws = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let tools = tools_over(ws.path(), store.path());
    let update = |status: &str| {
        Parameters(StatusArgs { plan: Some(vec![PlanStep { step: "Check output".into(), status: status.into() }]) })
    };
    assert!(text_of(&tools.job_status(update("active")).unwrap()).contains("Check output"));
    assert_eq!(tools.job_status(update("unknown")).unwrap().is_error, Some(true));
    drop(tools);
    let tools = tools_over(ws.path(), store.path());
    let saved = tools.job_status(Parameters(StatusArgs { plan: None })).unwrap();
    assert!(text_of(&saved).contains("active"));
    let invalid = tools
        .lsp(Parameters(LspArgs {
            path: "../outside.rs".into(),
            operation: "definition".into(),
            line: 0,
            character: 0,
        }))
        .unwrap();
    assert_eq!(invalid.is_error, Some(true));
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", "/nonexistent")
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// The folder is not a repository but holds one (projects/ holding projects/<name>/): that repository's
/// .gitignore decides, for its own paths only.
#[test]
fn nested_repository_ignores_its_build_output() {
    let ws = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let app = ws.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    git(&app, &["init", "-q"]);
    fs::write(app.join(".gitignore"), "/target/\n").unwrap();
    fs::create_dir_all(ws.path().join("loose/target")).unwrap();
    let tools = tools_over(ws.path(), store.path());
    let ignored =
        tools.git_ignored(["app/target/debug/out.bin", "app/src/main.rs", "loose/target/x.txt", "top.txt"].into_iter());
    assert!(ignored.contains("app/target/debug/out.bin"), "{ignored:?}");
    assert!(!ignored.contains("app/src/main.rs"), "{ignored:?}");
    // Outside any repository nothing is ignored (another repository's rules never apply).
    assert!(!ignored.contains("loose/target/x.txt") && !ignored.contains("top.txt"), "{ignored:?}");
}

/// Only empty, real, unprotected folders inside the workspace are removed.
#[test]
fn removes_only_empty_unprotected_folders() {
    let ws = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    for dir in ["gone/inner", "kept", "locked/empty", "repo/.git/refs"] {
        fs::create_dir_all(ws.path().join(dir)).unwrap();
    }
    fs::write(ws.path().join("kept/file.txt"), "x").unwrap();
    std::os::unix::fs::symlink(ws.path().join("gone"), ws.path().join("link")).unwrap();
    let tools = tools_over(ws.path(), store.path());
    assert!(!tools.remove_empty_dir("gone"), "not empty yet");
    assert!(tools.remove_empty_dir("gone/inner") && tools.remove_empty_dir("gone"));
    assert!(!ws.path().join("gone").exists());
    assert!(!tools.remove_empty_dir("kept") && ws.path().join("kept/file.txt").exists());
    assert!(!tools.remove_empty_dir("locked/empty") && ws.path().join("locked/empty").is_dir());
    assert!(!tools.remove_empty_dir("repo/.git/refs") && ws.path().join("repo/.git/refs").is_dir());
    assert!(!tools.remove_empty_dir("link") && fs::symlink_metadata(ws.path().join("link")).is_ok());
    assert!(!tools.remove_empty_dir("../outside") && !tools.remove_empty_dir(""));
}

/// A whiteout over a real folder tree reports its files as deleted and every folder in it as gone.
#[test]
fn deleted_folder_tree_is_reported() {
    let lower = tempfile::tempdir().unwrap();
    let upper = tempfile::tempdir().unwrap();
    fs::create_dir_all(lower.path().join("probe/a/b")).unwrap();
    fs::create_dir_all(lower.path().join("probe/.git/objects")).unwrap();
    fs::write(lower.path().join("probe/a/file.txt"), "x").unwrap();
    if whiteout(&upper.path().join("probe")).is_err() {
        eprintln!("skipped: this system does not let unprivileged processes create overlay whiteouts");
        return;
    }
    let (changes, mut gone) = overlay_changes(upper.path(), lower.path());
    gone.sort();
    assert_eq!(changes.iter().map(|change| change.path.as_str()).collect::<Vec<_>>(), ["probe/a/file.txt"]);
    assert!(changes.iter().all(|change| change.source.is_none()));
    assert_eq!(gone, ["probe", "probe/a", "probe/a/b"]);
}
