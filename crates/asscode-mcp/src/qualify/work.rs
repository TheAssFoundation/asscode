//! The plan, the language server, grouped patches, registered commands and recipes.
use super::*;

/// job_status, lsp and patch_files.
pub(super) async fn plan_and_patches(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, .. } = run;
    let saved = call(client, "job_status", json!({"plan":[{"step":"verify","status":"active"}]})).await?;
    let read = call(client, "job_status", json!({})).await?;
    let invalid = call(client, "job_status", json!({"plan":[{"step":"verify","status":"invented"}]})).await?;
    suite.check(
        "job_status",
        "plan survives read and rejects unknown state",
        text(&saved).contains("verify") && text(&read).contains("active") && invalid.is_error == Some(true),
        text(&read),
    );
    let bad = call(client, "lsp", json!({"operation":"definition","path":"../gate.rs"})).await?;
    suite.check("lsp", "reject traversal", bad.is_error == Some(true), text(&bad));
    for (installed, path) in [
        (Path::new("/usr/bin/rust-analyzer").is_file(), "gate/src/main.rs"),
        (crate::clangd_available(), "gate/main.cpp"),
    ] {
        if !installed {
            continue;
        }
        for operation in ["definition", "references", "diagnostics"] {
            let reply = call(client, "lsp", json!({"operation":operation,"path":path,"line":1,"character":13})).await?;
            let body = text(&reply);
            let valid = match operation {
                "definition" => body.contains(path) && body.contains("\"line\": 0"),
                "references" => body.contains(path) && body.contains("\"line\": 1"),
                _ => serde_json::from_str::<serde_json::Value>(&body).ok().is_some_and(|reply| {
                    reply.as_array().is_some_and(|items| {
                        items.iter().any(|item| item["severity"] == 1 && item["message"].is_string())
                    })
                }),
            };
            suite.check("lsp", &format!("{path} {operation}"), reply.is_error != Some(true) && valid, body);
        }
    }
    let edits = json!([
        {"path":"patch-a.txt","old_text":"","new_text":"one\n"},
        {"path":"patch-b.txt","old_text":"","new_text":"two\n"}
    ]);
    call(client, "run_command", json!({"name":"echo_ok"})).await?;
    let preview = call(client, "patch_files", json!({"action":"preview","edits":edits})).await?;
    suite.check(
        "patch_files",
        "preview is read only",
        text(&preview).contains("+two") && !ws.join("patch-a.txt").exists(),
        text(&preview),
    );
    let before = call(client, "job_status", json!({})).await?;
    suite.check(
        "job_status",
        "read-only preview preserves passing evidence",
        text(&before).contains("passing command"),
        text(&before),
    );
    let mut bad = edits.clone();
    bad[1]["path"] = json!("protected/no.txt");
    let bad = call(client, "patch_files", json!({"action":"apply","edits":bad})).await?;
    suite.check(
        "patch_files",
        "invalid later edit prevents earlier writes",
        bad.is_error == Some(true) && !ws.join("patch-a.txt").exists(),
        text(&bad),
    );
    let applied = call(client, "patch_files", json!({"action":"apply","edits":edits})).await?;
    let group = text(&applied).split_whitespace().nth(2).and_then(|s| s.trim_end_matches(':').parse::<u32>().ok());
    suite.check(
        "patch_files",
        "applies the group",
        group.is_some()
            && fs::read(ws.join("patch-a.txt")).is_ok_and(|t| t == b"one\n")
            && fs::read(ws.join("patch-b.txt")).is_ok_and(|t| t == b"two\n"),
        text(&applied),
    );
    let after = call(client, "job_status", json!({})).await?;
    suite.check(
        "job_status",
        "patch invalidates the earlier command and shows changed paths",
        text(&after).contains("unverified")
            && text(&after).contains("patch-a.txt, patch-b.txt")
            && text(&after).contains("Changed this attempt"),
        text(&after),
    );
    let undone = call(client, "patch_files", json!({"action":"undo","group":group})).await?;
    suite.check(
        "patch_files",
        "undo only this group",
        undone.is_error != Some(true) && !ws.join("patch-a.txt").exists() && !ws.join("patch-b.txt").exists(),
        text(&undone),
    );
    Ok(())
}

/// run_command, recipe, a correction by the owner, and approvals.
pub(super) async fn commands_and_recipes(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let result = call(client, "run_command", json!({"name": "echo_ok"})).await?;
    suite.check(
        "run_command",
        "runs a routine command in the sandbox and reports exit 0",
        result.is_error != Some(true)
            && text(&result).contains("exit status 0")
            && text(&result).contains("qualify-ok"),
        text(&result),
    );
    let result = call(client, "run_command", json!({"name": "fail_cmd"})).await?;
    suite.check(
        "run_command",
        "a failing command is an error with its real exit status",
        result.is_error == Some(true) && text(&result).contains("exit status 1"),
        text(&result),
    );
    let save = |tool: &str, command: &str| json!({"action":"save","tool":tool,"command":command,"name":"check","note":"Quick smoke check"});
    for (tool, command) in [("run_command", "fail_cmd"), ("bash", "echo never-executed")] {
        let bad = call(client, "recipe", save(tool, command)).await?;
        suite.check("recipe", &format!("reject unproven {tool}"), bad.is_error == Some(true), text(&bad));
    }
    let saved = call(client, "recipe", save("run_command", "echo_ok")).await?;
    let list = call(client, "recipe", json!({"action":"list"})).await?;
    let get = call(client, "recipe", json!({"action":"get","name":"check"})).await?;
    suite.check(
        "recipe",
        "only saves a successful command; retrieves without approval or execution",
        saved.is_error != Some(true)
            && text(&list).contains("check")
            && text(&get).contains("echo_ok")
            && text(&get).contains("Quick smoke check")
            && !text(&get).contains("approval_id"),
        text(&get),
    );
    crate::updates::steer(&fixture.root, "Keep the empty case")?;
    let next = call(client, "read_file", json!({"path":"hello.txt"})).await?;
    let later = call(client, "read_file", json!({"path":"hello.txt"})).await?;
    suite.check(
        "protocol",
        "steering delivered once, in a separate block on the next tool result",
        next.content.len() == 2
            && text(&next).contains("Owner correction (applies now): Keep the empty case")
            && text(&next).contains(crate::updates::RULES_FIRST)
            && text(&later) == "hello world\n"
            && crate::updates::pending(&fixture.root).is_empty(),
        text(&next),
    );
    let result = call(client, "run_command", json!({"name": "rm -rf /"})).await?;
    suite.check("run_command", "an unregistered command is refused", result.is_error == Some(true), text(&result));
    let result = call(client, "run_command", json!({"name": "echo_gated"})).await?;
    let pending = text(&result);
    let id = pending
        .split("Request #")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|id| id.parse::<i64>().ok());
    suite.check(
        "run_command",
        "a gated command waits for approval and does not run",
        id.is_some() && !pending.contains("gated-ran"),
        pending.clone(),
    );
    if let Some(id) = id {
        let result = call(client, "run_command", json!({"name": "echo_gated", "approval_id": id})).await?;
        suite.check(
            "run_command",
            "an undecided approval does not run it",
            result.is_error == Some(true) && !text(&result).contains("gated-ran"),
            text(&result),
        );
        asscode_store::approvals::Approvals::open(&fixture.store, true)?.decide(id, true, "qualification")?;
        let result = call(client, "run_command", json!({"name": "echo_gated", "approval_id": id})).await?;
        suite.check(
            "run_command",
            "runs once after the owner allows it",
            result.is_error != Some(true) && text(&result).contains("gated-ran"),
            text(&result),
        );
        let result = call(client, "run_command", json!({"name": "echo_gated", "approval_id": id})).await?;
        suite.check(
            "run_command",
            "the same approval cannot be replayed",
            result.is_error == Some(true) && !text(&result).contains("gated-ran"),
            text(&result),
        );
        let result = call(client, "run_command", json!({"name": "echo_ok", "approval_id": id})).await?;
        suite.check(
            "run_command",
            "an approval cannot be reused for another command",
            !text(&result).contains("gated-ran"),
            text(&result),
        );
    }
    Ok(())
}
