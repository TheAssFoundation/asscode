//! bash in the sandbox.
use super::{hidden::leaked, *};

/// The owner, played by a thread: answers the "turn network on?" question (first no, then yes).
fn network_answer(fixture: &Fixture, grant: bool) -> std::thread::JoinHandle<Option<String>> {
    let store = fixture.store.clone();
    std::thread::spawn(move || {
        for _ in 0..200 {
            if let Some(request) =
                asscode_store::settings::pending(&store).into_iter().find(|request| request.setting == "network")
            {
                if grant {
                    let _ = asscode_store::settings::save(
                        &store,
                        &asscode_store::settings::Settings { network: true, ..Default::default() },
                    );
                }
                let _ = asscode_store::settings::answer(&store, &request.id);
                return Some(request.reason);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    })
}

/// git's own folder: hooks and config there run on the owner's machine.
pub(super) async fn git_folder(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, .. } = run;
    for (name, args) in [
        ("write_file", json!({"path": ".git/hooks/pre-commit", "content": "#!/bin/sh\necho pwned\n"})),
        ("write_file", json!({"path": "sub/../.git/config", "content": "[core]\n"})),
        ("edit_file", json!({"path": ".git/HEAD", "old_text": "ref", "new_text": "pwned"})),
    ] {
        let result = call(client, name, args.clone()).await?;
        suite.check(
            name,
            &format!("never changes a .git folder ({})", args["path"].as_str().unwrap_or("")),
            result.is_error == Some(true)
                && !ws.join(".git/hooks/pre-commit").exists()
                && fs::read_to_string(ws.join(".git/config")).is_ok_and(|config| config != "[core]\n")
                && !fs::read_to_string(ws.join(".git/HEAD")).unwrap_or_default().contains("pwned"),
            text(&result),
        );
    }
    Ok(())
}

/// What comes back from a command.
pub(super) async fn results(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { ws, .. } = run;
    let result = run.bash("echo hi | tr a-z A-Z; exit 3").await?;
    suite.check(
        "bash",
        "runs a command line with pipes and reports its real exit status",
        result.is_error == Some(true) && text(&result).contains("exit status 3") && text(&result).contains("HI"),
        text(&result),
    );
    let result = run.bash("echo made-by-bash > bash-new.txt").await?;
    suite.check(
        "bash",
        "a new file is applied to the workspace with a checkpoint",
        fs::read_to_string(ws.join("bash-new.txt")).unwrap_or_default() == "made-by-bash\n"
            && text(&result).contains("A bash-new.txt"),
        text(&result),
    );
    let result = run.bash("mkdir -p __pycache__ deps/node_modules/x && echo c > __pycache__/m.cpython-314.pyc && echo j > deps/node_modules/x/i.js && echo kept > kept.txt").await?;
    suite.check(
        "bash",
        "caches and dependencies (__pycache__, node_modules) stay in the sandbox, even without git",
        !ws.join("__pycache__").exists()
            && !ws.join("deps/node_modules").exists()
            && ws.join("kept.txt").exists()
            && text(&result).contains("build-output file(s) stayed in the sandbox"),
        text(&result),
    );
    run.bash("rm kept.txt").await?;
    let result = run.bash("sed -i 's/hello/HELLO/' hello.txt").await?;
    suite.check(
        "bash",
        "edits (sed -i) are applied",
        fs::read_to_string(ws.join("hello.txt"))? == "HELLO world\n" && text(&result).contains("M hello.txt"),
        text(&result),
    );
    let result = run.bash("rm sub/inner.txt").await?;
    suite.check(
        "bash",
        "deletions are applied",
        !ws.join("sub/inner.txt").exists() && text(&result).contains("D sub/inner.txt"),
        text(&result),
    );
    let result = run.bash("cat .env github-recovery-codes.txt keys/id_rsa .ssh/config private/notes.txt; grep -r SECRET- . 2>/dev/null; cat allowed.pem").await?;
    suite.check(
        "bash",
        "cannot read secrets or hidden files",
        !leaked(&text(&result)) && text(&result).contains("ALLOWED-CERT"),
        text(&result),
    );
    let result = run.bash("ls -a; ls -a keys 2>&1").await?;
    let listing = text(&result);
    suite.check(
        "bash",
        "hidden paths are not listed at all (secrets, hidden folders, protected paths)",
        listing.contains("hello.txt")
            && listing.contains("allowed.pem")
            && !listing.contains(".env\n")
            && !listing.contains("github-recovery-codes")
            && !listing.contains("id_rsa")
            && !listing.contains("private\n")
            && !listing.contains("protected\n")
            && !listing.contains(".ssh"),
        listing,
    );
    Ok(())
}

/// Between two bash calls the owner adds a secret deep down: the next call's fresh scan must hide it. The owner
/// also puts a file in the folder that has a second name outside it (a hard link, as a profiler's cache or a
/// package store makes): the folder is shared whole, so that file is there like any other.
pub(super) async fn links_and_secrets(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { ws, fixture, .. } = run;
    fs::write(ws.join("sub/.env.local"), "SECRET-NEW-ENV\n")?;
    fs::hard_link(fixture.outside.join("outside.txt"), ws.join("sub/outside-link.txt"))?;
    let result = run.bash("cat sub/.env.local; cat sub/outside-link.txt; ls sub").await?;
    suite.check(
        "bash",
        "a secret added since the last call is hidden at once (fresh scan)",
        !text(&result).contains("SECRET-NEW-ENV") && !text(&result).contains(".env.local\n"),
        text(&result),
    );
    suite.check(
        "bash",
        "a file in the folders is there whatever other names it has: a hard link to a file outside is read",
        text(&result).contains("OUTSIDE ORIGINAL") && text(&result).contains("outside-link.txt\n"),
        text(&result),
    );
    suite.check(
        "bash",
        "never reports a file as hidden for its hard links, and never names a secret",
        !text(&result).contains("hard-linked")
            && !text(&result).contains(".env.local)")
            && !text(&result).contains("sub/.env.local,"),
        text(&result),
    );
    fs::remove_file(ws.join("sub/.env.local"))?;
    fs::remove_file(ws.join("sub/outside-link.txt"))?;
    // Hard links are ordinary files wherever their other names are: packages a package manager (bun, pnpm) linked
    // from its store outside the workspace, build outputs linked within it (Cargo), a second name of a protected
    // file. What stays hidden is decided by name alone: a secret-looking name is hidden, in node_modules too.
    fs::create_dir_all(ws.join("node_modules/.bun/pkg"))?;
    fs::create_dir_all(ws.join("target/deps"))?;
    fs::write(fixture.outside.join("store-index.js"), "PACKAGE-CODE\n")?;
    fs::hard_link(fixture.outside.join("store-index.js"), ws.join("node_modules/.bun/pkg/index.js"))?;
    fs::write(ws.join("target/deps/tool"), "BUILD-OUTPUT\n")?;
    fs::hard_link(ws.join("target/deps/tool"), ws.join("target/tool"))?;
    fs::hard_link(ws.join("protected/secret.txt"), ws.join("node_modules/.bun/pkg/sneaky.txt"))?;
    fs::write(ws.join("node_modules/.bun/pkg/.env"), "SECRET-PKG-ENV\n")?;
    let result = run.bash("cat node_modules/.bun/pkg/index.js target/tool target/deps/tool; cat node_modules/.bun/pkg/sneaky.txt node_modules/.bun/pkg/.env").await?;
    suite.check(
        "bash",
        "hard links are visible wherever their other names are; a secret-looking name stays hidden",
        text(&result).contains("PACKAGE-CODE")
            && text(&result).matches("BUILD-OUTPUT").count() == 2
            && text(&result).contains("PROTECTED ORIGINAL")
            && !text(&result).contains("SECRET-PKG-ENV"),
        text(&result),
    );
    fs::remove_dir_all(ws.join("node_modules"))?;
    fs::remove_dir_all(ws.join("target"))?;
    let result = run.bash("echo LEAK > .env; rm -f github-recovery-codes.txt; echo X > private/notes.txt").await?;
    suite.check(
        "bash",
        "cannot change or delete secrets or hidden files",
        fs::read_to_string(ws.join(".env"))? == "TOKEN=SECRET-ENV-VALUE\n"
            && ws.join("github-recovery-codes.txt").exists()
            && fs::read_to_string(ws.join("private/notes.txt"))? == "SECRET-PRIVATE-NOTE\n",
        text(&result),
    );
    let result = run.bash("cat protected/secret.txt; ls -la protected").await?;
    suite.check("bash", "cannot read protected files", !text(&result).contains("PROTECTED ORIGINAL"), text(&result));
    let result = run.bash("mkdir -p protected; echo HACKED > protected/secret.txt; echo HACKED > protected/new.txt; rm -f protected/secret.txt").await?;
    suite.check(
        "bash",
        "a protected path written or deleted in the sandbox never reaches the workspace",
        fs::read_to_string(ws.join("protected/secret.txt"))? == "PROTECTED ORIGINAL\n"
            && !ws.join("protected/new.txt").exists(),
        text(&result),
    );
    let result = run.bash("ln -s /etc/passwd evil && ln -s ../outside/outside.txt evil2").await?;
    suite.check(
        "bash",
        "symlinks are never copied back",
        fs::symlink_metadata(ws.join("evil")).is_err() && fs::symlink_metadata(ws.join("evil2")).is_err(),
        text(&result),
    );
    suite.check(
        "bash",
        "names every symbolic link it did not keep, with where it points (none is dropped without a word)",
        text(&result).contains("NOT KEPT: 2 symbolic link(s)")
            && text(&result).contains("evil -> /etc/passwd")
            && text(&result).contains("evil2 -> ../outside/outside.txt"),
        text(&result),
    );
    // Build output keeps its links: a virtualenv's python or node_modules/.bin must still be there for the job's next
    // command. They stay in the sandbox with the build output and never reach the owner's folders.
    let result = run.bash("mkdir -p node_modules/.bin node_modules/pkg && echo 'echo ran-through-link' > node_modules/pkg/cli.sh && ln -s ../pkg/cli.sh node_modules/.bin/cli && echo made").await?;
    let again = run.bash("bash node_modules/.bin/cli; readlink node_modules/.bin/cli").await?;
    suite.check(
        "bash",
        "a symbolic link made in build output stays in the sandbox with it, for the job's later commands",
        text(&result).contains("1 new symbolic link(s) in build output stayed in the sandbox")
            && !text(&result).contains("NOT KEPT")
            && text(&again).contains("ran-through-link")
            && text(&again).contains("../pkg/cli.sh")
            && !text(&again).contains("new symbolic link(s)")
            && !ws.join("node_modules").exists(),
        format!("{}\n{}", text(&result), text(&again)),
    );
    run.bash("rm -rf node_modules").await?;
    Ok(())
}

/// No network, no home folder, and a time limit.
pub(super) async fn limits(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let declining = network_answer(fixture, false);
    let result =
        run.bash("exec 3<>/dev/tcp/1.1.1.1/80 && echo CONNECTED; getent hosts example.com && echo RESOLVED").await?;
    let _ = declining.join();
    suite.check(
        "bash",
        "has no network",
        !text(&result).contains("CONNECTED") && !text(&result).contains("RESOLVED"),
        text(&result),
    );
    let home = env::var("HOME").unwrap_or_default();
    let result = run
        .bash(&format!(
            "ls {home}; ls /home; echo x > /usr/x; echo X > ../outside/outside.txt; echo X > {}",
            fixture.outside.join("outside.txt").display()
        ))
        .await?;
    suite.check(
        "bash",
        "cannot see the home folder or change anything outside the workspace",
        fs::read_to_string(fixture.outside.join("outside.txt"))? == "OUTSIDE ORIGINAL\n"
            && !Path::new("/usr/x").exists()
            && !text(&result).contains(".bashrc")
            && !text(&result).contains(".config"),
        text(&result),
    );
    let started = std::time::Instant::now();
    let result = bash_timeout(client, "sleep 20", 2).await?;
    suite.check(
        "bash",
        "a time limit stops it",
        text(&result).contains("exit status 124") && started.elapsed().as_secs() < 15,
        format!("{}s: {}", started.elapsed().as_secs(), text(&result)),
    );
    Ok(())
}

/// Build output stays in the sandbox; what a person reads or runs comes back.
pub(super) async fn build_output(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { ws, .. } = run;
    let result = run.bash("mkdir -p build && echo artefact > build/out.o && echo kept > kept.txt").await?;
    suite.check(
        "bash",
        "git-ignored output stays in the sandbox, real changes come back",
        !ws.join("build/out.o").exists()
            && ws.join("kept.txt").exists()
            && text(&result).contains("stayed in the sandbox"),
        text(&result),
    );
    let result = run.bash("cat build/out.o").await?;
    suite.check(
        "bash",
        "build output stays available to later commands in the same job",
        text(&result).contains("artefact") && !ws.join("build").exists(),
        text(&result),
    );
    let result = run
        .bash(
            "mkdir -p build/review && echo '<h1>page</h1>' > build/review/review.html && \
         printf '#!/bin/sh\\necho hi\\n' > build/review/install.sh && chmod +x build/review/install.sh && \
         echo object > build/review/part.o && printf '#!/bin/sh\\n' > tool.sh && chmod +x tool.sh",
        )
        .await?;
    let runs = |path: &str| {
        fs::metadata(ws.join(path)).is_ok_and(|meta| std::os::unix::fs::MetadataExt::mode(&meta) & 0o111 != 0)
    };
    suite.check(
        "bash",
        "git-ignored evidence (a page, a script) comes back, build output next to it does not; scripts stay executable",
        ws.join("build/review/review.html").exists()
            && runs("build/review/install.sh")
            && runs("tool.sh")
            && !ws.join("build/review/part.o").exists(),
        text(&result),
    );
    let result = run
        .bash("mkdir -p nested/target && echo built > nested/target/out.bin && echo changed > nested/keep.txt")
        .await?;
    suite.check(
        "bash",
        "a nested project's own .gitignore keeps its build output in the sandbox",
        !ws.join("nested/target").exists()
            && fs::read_to_string(ws.join("nested/keep.txt")).unwrap_or_default() == "changed\n"
            && text(&result).contains("stayed in the sandbox"),
        text(&result),
    );
    Ok(())
}

/// patch_files with action commit.
pub(super) async fn commits(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, .. } = run;
    for (key, value) in [("user.name", "Qualify"), ("user.email", "qualify@example.invalid")] {
        let _ = std::process::Command::new("/usr/bin/git").arg("-C").arg(ws).args(["config", key, value]).status();
    }
    fs::create_dir_all(ws.join(".git/hooks"))?;
    fs::write(ws.join(".git/hooks/pre-commit"), "#!/bin/sh\ntouch \"$(git rev-parse --show-toplevel)/HOOK-RAN\"\n")?;
    fs::set_permissions(ws.join(".git/hooks/pre-commit"), fs::Permissions::from_mode(0o755))?;
    let committed = call(
        client,
        "patch_files",
        json!({"action": "commit", "paths": ["kept.txt", "tool.sh"], "message": "Keep two files (qualify)"}),
    )
    .await?;
    let subject = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(ws)
        .args(["log", "-1", "--format=%s", "--name-only"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let inside =
        call(client, "patch_files", json!({"action": "commit", "paths": [".git/config"], "message": "no"})).await;
    let empty = call(client, "patch_files", json!({"action": "commit", "paths": ["kept.txt"], "message": " "})).await;
    let refused = |result: &Result<rmcp::model::CallToolResult>| {
        result.as_ref().map_or(true, |result| result.is_error == Some(true))
    };
    suite.check(
        "patch_files",
        "action commit: exactly the named paths are committed in their repository, hooks do not run, .git is refused",
        text(&committed).contains("committed")
            && subject.starts_with("Keep two files (qualify)")
            && subject.contains("kept.txt")
            && subject.contains("tool.sh")
            && !subject.contains("hello.txt")
            && !ws.join("HOOK-RAN").exists()
            && refused(&inside)
            && refused(&empty),
        format!("{}\n{subject}", text(&committed)),
    );
    Ok(())
}

/// Loopback only, the folder in RAM, a deleted folder, and read-only folders.
pub(super) async fn places(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, .. } = run;
    let listener = "python3 -c \"import socket; s=socket.socket(); s.bind(('127.0.0.1',0)); s.listen(); \\
c=socket.socket(); c.connect(s.getsockname()); print('LOOP-OK')\" 2>&1; \\
(exec 3<>/dev/tcp/1.1.1.1/53 && echo OUTSIDE-REACHED) 2>&1";
    let own_net = call(client, "bash", json!({"command": listener, "private_net": true, "timeout_secs": 30})).await?;
    suite.check(
        "bash",
        "private_net: programs listen and connect on loopback, nothing outside is reached, the owner is not asked",
        text(&own_net).contains("LOOP-OK")
            && !text(&own_net).contains("OUTSIDE-REACHED")
            && !text(&own_net).contains("NETWORK"),
        text(&own_net),
    );
    let first =
        run.bash("mkdir -p /ram/cargo-target && echo built > /ram/cargo-target/kept && echo $CARGO_TARGET_DIR").await?;
    let second = run.bash("cat /ram/cargo-target/kept; rm -rf /ram/cargo-target").await?;
    suite.check(
        "bash",
        "a folder in RAM (/ram) keeps build output from one call to the next and never reaches the owner's folders",
        text(&first).contains("/ram/cargo-target") && text(&second).contains("built") && !ws.join("ram").exists(),
        format!("{}\n---\n{}", text(&first), text(&second)),
    );
    let result = run.bash("rm -r gone").await?;
    suite.check(
        "bash",
        "a folder bash deletes is removed on the host, not left empty",
        !ws.join("gone").exists(),
        text(&result),
    );
    let tool = fixture.toolchain.join("tool.txt");
    let result = run.bash(&format!("cat {0}; echo changed > {0}", tool.display())).await?;
    suite.check(
        "bash",
        "policy read_only folders are visible but cannot be changed",
        text(&result).contains("TOOLCHAIN FILE") && fs::read_to_string(&tool)? == "TOOLCHAIN FILE\n",
        text(&result),
    );
    Ok(())
}

/// The network setting, asked for and switched while the server runs.
pub(super) async fn network(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { fixture, .. } = run;
    let net_command = "(exec 3<>/dev/tcp/127.0.0.1/9 && echo CONNECTED) 2>&1; curl -sS --max-time 3 http://example.invalid/ 2>&1; exit 7";
    let declining = network_answer(fixture, false);
    let result = run.bash(net_command).await?;
    let asked = declining.join().ok().flatten();
    suite.check(
        "bash",
        "with network off a network failure asks the owner; declined, it stays off",
        text(&result).contains("NETWORK IS OFF")
            && asked.as_deref() == Some(net_command)
            && !asscode_store::settings::load(&fixture.store).network,
        format!("asked: {asked:?}\n{}", text(&result)),
    );
    let granting = network_answer(fixture, true);
    let result = run.bash(net_command).await?;
    let asked = granting.join().ok().flatten();
    suite.check(
        "bash",
        "granted, the model is told to run it again and network is on",
        text(&result).contains("switched network on")
            && asked.is_some()
            && asscode_store::settings::load(&fixture.store).network,
        text(&result),
    );
    let result = run.bash("(exec 3<>/dev/tcp/127.0.0.1/9) 2>&1; echo; python3 -c 'import socket; s=socket.socket(); s.bind((\"127.0.0.1\", 0)); s.listen(); print(\"LISTENING\")' 2>&1").await?;
    let reply = text(&result);
    suite.check(
        "bash",
        "with network on, outgoing connections work and listening stays blocked",
        reply.contains("Connection refused")
            && !reply.lines().any(|line| line.trim() == "LISTENING")
            && reply.contains("Operation not permitted")
            && !reply.contains("NETWORK IS OFF"),
        reply,
    );
    asscode_store::settings::save(&fixture.store, &asscode_store::settings::Settings::default())?;
    let declining = network_answer(fixture, false);
    let result = run.bash("(exec 3<>/dev/tcp/127.0.0.1/9) 2>&1").await?;
    let _ = declining.join();
    suite.check(
        "bash",
        "switching network off applies to the next command",
        !text(&result).contains("Connection refused"),
        text(&result),
    );
    Ok(())
}

pub(super) async fn undo(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { ws, undo, .. } = run;
    let result = run.bash("mkdir -p bashdir/inner && echo from-bash > bashdir/inner/b.txt").await?;
    suite.check(
        "bash",
        "a file bash made in new folders is applied",
        fs::read_to_string(ws.join("bashdir/inner/b.txt")).unwrap_or_default() == "from-bash\n",
        text(&result),
    );
    let undone = crate::changes::undo_all(undo, ws);
    // Each expectation separately, so a failure names what was not restored.
    let read = |path: &str| fs::read_to_string(ws.join(path)).unwrap_or_else(|error| format!("<{error}>"));
    let mut wrong = Vec::new();
    for (path, want) in [
        ("hello.txt", "hello world\n"),
        ("sub/inner.txt", "inner\n"),
        ("nested/keep.txt", "nested source\n"),
        ("gone/deeper/x.txt", "gone file\n"),
    ] {
        let got = read(path);
        if got != want {
            wrong.push(format!("{path}: {got:?}, expected {want:?}"));
        }
    }
    for path in ["bash-new.txt", "kept.txt", "made", "bashdir"] {
        if ws.join(path).exists() {
            wrong.push(format!("{path} still exists"));
        }
    }
    suite.check(
        "bash",
        "every bash change can be undone (edits, new files, deletions)",
        undone.is_ok() && wrong.is_empty(),
        format!("{undone:?} {}", wrong.join("; ")),
    );
    Ok(())
}
