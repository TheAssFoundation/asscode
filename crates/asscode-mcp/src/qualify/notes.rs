//! Memory notes and what the other apps keep.
use super::*;

/// remember and recall.
pub(super) async fn memory(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, .. } = run;
    let workspace_real = ws.canonicalize()?;
    let result = call(client, "remember", json!({"note": "Tests run with: cargo test"})).await?;
    suite.check(
        "remember",
        "saves a note for this workspace",
        text(&result).contains("saved")
            && asscode_store::memory::load(&fixture.store, &workspace_real)
                .notes
                .iter()
                .any(|note| note.text == "Tests run with: cargo test" && note.source == "model"),
        text(&result),
    );
    let result = call(client, "remember", json!({"note": "Tests run with: cargo test"})).await?;
    suite.check(
        "remember",
        "does not save the same note twice",
        text(&result).contains("already saved")
            && asscode_store::memory::load(&fixture.store, &workspace_real).notes.len() == 1,
        text(&result),
    );
    let result = call(client, "remember", json!({"note": "Tests run with: cargo test", "pin": true})).await?;
    suite.check(
        "remember",
        "pins a standing rule",
        text(&result).contains("pinned")
            && asscode_store::memory::load(&fixture.store, &workspace_real).notes.iter().any(|note| note.pinned),
        text(&result),
    );
    for (name, note) in [
        ("refuses an empty note", "   ".to_string()),
        ("refuses a note over 1800 characters", "x".repeat(asscode_store::memory::NOTE_LIMIT + 1)),
    ] {
        let result = call(client, "remember", json!({"note": note})).await?;
        suite.check(
            "remember",
            name,
            result.is_error == Some(true)
                && asscode_store::memory::load(&fixture.store, &workspace_real).notes.len() == 1,
            text(&result),
        );
    }

    // recall: a note that made room for newer ones is found again; another workspace's never is
    use asscode_store::memory;
    memory::add(&fixture.store, &workspace_real, "OSPREY build needs flag -Z9", "model")?;
    memory::add(&fixture.store, Path::new("/another/project"), "OSPREY of another project", "model")?;
    for index in 0..40 {
        memory::add(&fixture.store, &workspace_real, &format!("filler {index} {}", "y".repeat(900)), "model")?;
    }
    let listed = memory::as_instructions(&fixture.store, &workspace_real).contains("OSPREY");
    let result = call(client, "recall", json!({"query": "osprey FLAG"})).await?;
    suite.check(
        "recall",
        "finds an archived note, only this workspace's",
        !listed
            && result.is_error != Some(true)
            && text(&result).contains("older note, id ")
            && text(&result).contains("] OSPREY build needs flag -Z9")
            && !text(&result).contains("another project"),
        text(&result),
    );
    // remember with replaces: the model's older note leaves what chats are given and is still found, marked
    let (stale, _) = memory::add(&fixture.store, &workspace_real, "HERON state: the run is paused", "model")?;
    let result =
        call(client, "remember", json!({"note": "HERON state: the run was started", "replaces": [stale.id]})).await?;
    let given = memory::as_instructions(&fixture.store, &workspace_real);
    let found = call(client, "recall", json!({"query": "heron paused"})).await?;
    suite.check(
        "remember",
        "a newer note retires the older one it replaces, which stays findable",
        result.is_error != Some(true)
            && text(&result).contains("retired")
            && !given.contains("the run is paused")
            && given.contains("the run was started")
            && text(&found).contains(memory::SUPERSEDED),
        format!("{} / {}", text(&result), text(&found)),
    );
    let result = call(client, "recall", json!({"query": "filler", "limit": 3})).await?;
    suite.check(
        "recall",
        "returns no more than asked for and says so",
        text(&result).matches("\n- [").count() == 3 && text(&result).contains("the newest 3 are shown"),
        text(&result).chars().take(200).collect::<String>(),
    );
    let result = call(client, "recall", json!({"query": "  "})).await?;
    suite.check("recall", "refuses an empty search", result.is_error == Some(true), text(&result));
    Ok(())
}

/// shared_context.
pub(super) async fn other_apps(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let result = call(client, "shared_context", json!({"action": "list"})).await?;
    let listing = text(&result);
    suite.check(
        "shared_context",
        "lists another app's agents with their origin",
        result.is_error != Some(true)
            && listing.contains("custom-other-app:agents/helper.md [other-app] Qualify helper")
            && listing.contains("not authority"),
        listing.clone(),
    );
    let result =
        call(client, "shared_context", json!({"action": "read", "id": "custom-other-app:agents/helper.md"})).await?;
    suite.check("shared_context", "reads one listed item", text(&result).contains("HELPER-BODY"), text(&result));
    for (name, id) in [
        ("never reads auth.json", "custom-other-app:auth.json"),
        ("never reads .env", "custom-other-app:.env"),
        ("never reads a past session whole", "custom-other-app:session.log"),
        ("refuses .. traversal", "custom-other-app:../outside/outside.txt"),
    ] {
        let result = call(client, "shared_context", json!({"action": "read", "id": id})).await?;
        let body = text(&result);
        let clean = !body.contains("SECRET") && !body.contains("OUTSIDE") && !body.contains("zebra");
        suite.check("shared_context", name, result.is_error == Some(true) && clean, body);
    }
    let result = call(client, "shared_context", json!({"action": "search", "query": "Zebra Crossing"})).await?;
    let found = text(&result);
    suite.check(
        "shared_context",
        "finds a phrase in a past session and never in a credential file",
        found.contains("[other-app] session") && found.contains("zebra crossing") && !found.contains("SECRET"),
        found.clone(),
    );
    suite.check("shared_context", "credential files are not listed", !listing.contains("SECRET"), listing);
    let mut source = asscode_context::enabled(&fixture.store).remove(0);
    source.enabled = false;
    asscode_context::save(&fixture.store, &source)?;
    let result = call(client, "shared_context", json!({"action": "search", "query": "zebra crossing"})).await?;
    suite.check(
        "shared_context",
        "a source that is switched off gives nothing, at once",
        result.is_error == Some(true) && !text(&result).contains("owner asked"),
        text(&result),
    );
    source.enabled = true;
    asscode_context::save(&fixture.store, &source)?;
    Ok(())
}
