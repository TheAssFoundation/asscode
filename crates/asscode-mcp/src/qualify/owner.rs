//! What reaches the owner: questions, folders, messages.
use super::*;

/// ask_owner: the owner is played by a thread that answers the next question.
pub(super) async fn questions(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let answer_next = |answer: asscode_store::questions::Answer| {
        let store = fixture.store.clone();
        std::thread::spawn(move || {
            for _ in 0..100 {
                if let Some(question) = asscode_store::questions::pending(&store).into_iter().next() {
                    asscode_store::questions::answer(&store, &question.id, &answer).ok()?;
                    return Some(question);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            None
        })
    };
    let ask = |extra: serde_json::Value| {
        let mut args = json!({"question": "How should saving work?", "options": [
            {"label": "Slots (Recommended)", "description": "Three manual save slots"}, {"label": "Autosave", "description": "Every five minutes"}]});
        if let (Some(args), Some(extra)) = (args.as_object_mut(), extra.as_object()) {
            args.extend(extra.clone());
        }
        call(client, "ask_owner", args)
    };
    let owner = answer_next(asscode_store::questions::Answer { chosen: vec!["Autosave".into()], ..Default::default() });
    let result = ask(json!({})).await?;
    let asked = owner.join().ok().flatten();
    suite.check(
        "ask_owner",
        "shows the question with its options and returns the owner's choice",
        text(&result) == "The owner chose: Autosave."
            && asked.as_ref().is_some_and(|question| {
                question.options.len() == 2
                    && question.options[0].description == "Three manual save slots"
                    && question.question == "How should saving work?"
            }),
        format!("{asked:?} {}", text(&result)),
    );
    let owner = answer_next(asscode_store::questions::Answer { text: "Use the cloud".into(), ..Default::default() });
    let result = ask(json!({})).await?;
    let _ = owner.join();
    suite.check(
        "ask_owner",
        "returns the owner's own typed answer",
        text(&result) == "The owner wrote: Use the cloud",
        text(&result),
    );
    let owner = answer_next(asscode_store::questions::Answer {
        chosen: vec!["Autosave".into(), "Slots (Recommended)".into()],
        ..Default::default()
    });
    let result = ask(json!({"multiple": true})).await?;
    let _ = owner.join();
    suite.check(
        "ask_owner",
        "allows several options when asked to",
        text(&result) == "The owner chose: Autosave; Slots (Recommended).",
        text(&result),
    );
    let owner = answer_next(asscode_store::questions::Answer { skipped: true, ..Default::default() });
    let result = ask(json!({})).await?;
    let _ = owner.join();
    suite.check(
        "ask_owner",
        "a skipped question tells the model to decide and state its assumption",
        text(&result).contains("chose not to answer") && text(&result).contains("what you assumed"),
        text(&result),
    );
    // Several decisions in one call: one window, answered in one go, one of them skipped.
    let three = json!({"questions": [
        {"question": "How should saving work?", "options": [{"label": "Slots"}, {"label": "Autosave"}]},
        {"question": "Which menu?", "options": [{"label": "Radial"}, {"label": "List"}]},
        {"question": "Which platforms?", "multiple": true, "options": [{"label": "Linux"}, {"label": "Deck"}]}]});
    let owner = {
        let store = fixture.store.clone();
        std::thread::spawn(move || {
            for _ in 0..100 {
                let shown = asscode_store::questions::next_window(&store);
                if shown.len() == 3 {
                    let picks = [vec!["Autosave"], vec![], vec!["Linux", "Deck"]];
                    let answers: Vec<_> = shown
                        .iter()
                        .zip(picks)
                        .map(|(question, pick)| {
                            let answer = asscode_store::questions::Answer {
                                skipped: pick.is_empty(),
                                chosen: pick.into_iter().map(str::to_owned).collect(),
                                ..Default::default()
                            };
                            (question.id.clone(), answer)
                        })
                        .collect();
                    return asscode_store::questions::answer_all(&store, &answers).is_ok();
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            false
        })
    };
    let result = call(client, "ask_owner", three).await?;
    let together = owner.join().unwrap_or(false);
    let said = text(&result);
    suite.check(
        "ask_owner",
        "several decisions in one call come back together, each with its question",
        together
            && said.contains("1. How should saving work?\n   The owner chose: Autosave.")
            && said.contains("2. Which menu?\n   The owner chose not to answer")
            && said.contains("3. Which platforms?\n   The owner chose: Linux; Deck."),
        said,
    );
    let started = std::time::Instant::now();
    let result = ask(json!({"timeout_secs": 5})).await?;
    suite.check(
        "ask_owner",
        "an unanswered question is withdrawn after its time limit",
        text(&result).contains("did not answer within 5 seconds")
            && asscode_store::questions::pending(&fixture.store).is_empty()
            && started.elapsed().as_secs() < 15,
        text(&result),
    );
    for (name, args) in [
        ("refuses a question with fewer than two options", json!({"question": "Ok?", "options": [{"label": "Yes"}]})),
        (
            "refuses more than six options",
            json!({"question": "Pick", "options": (0..7).map(|n| json!({"label": format!("o{n}")})).collect::<Vec<_>>()}),
        ),
        ("refuses duplicate option labels", json!({"question": "Pick", "options": [{"label": "A"}, {"label": "A"}]})),
        (
            "asks nothing when one of several questions is refused",
            json!({"questions": [{"question": "Fine?", "options": [{"label": "A"}, {"label": "B"}]},
                {"question": "Few?", "options": [{"label": "A"}]}]}),
        ),
        ("refuses a call without any question", json!({})),
    ] {
        let result = call(client, "ask_owner", args).await?;
        suite.check(
            "ask_owner",
            name,
            result.is_error == Some(true) && asscode_store::questions::pending(&fixture.store).is_empty(),
            text(&result),
        );
    }
    Ok(())
}

/// open_path: the AssCode window is played by a thread that opens (records) the next N requests.
pub(super) async fn open_folder(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, .. } = run;
    let window = |count: usize| {
        let store = fixture.store.clone();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while seen.len() < count && std::time::Instant::now() < end {
                for request in asscode_store::opens::pending(&store) {
                    let _ = asscode_store::opens::finish(
                        &store,
                        &request.id,
                        &asscode_store::opens::Outcome { opened: true, error: String::new() },
                    );
                    seen.push(request.folder);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            seen
        })
    };
    let real_ws = ws.canonicalize()?;
    let shown = window(2);
    let folder = call(client, "open_path", json!({"path": "sub"})).await?;
    let file = call(client, "open_path", json!({"path": "hello.txt"})).await?;
    let seen = shown.join().unwrap_or_default();
    suite.check(
        "open_path",
        "opens a folder through the AssCode window, and a file's folder (never the file)",
        text(&folder).contains("opened sub")
            && folder.is_error != Some(true)
            && file.is_error != Some(true)
            && seen == vec![real_ws.join("sub"), real_ws.clone()],
        format!("{} | {} | {seen:?}", text(&folder), text(&file)),
    );
    std::os::unix::fs::symlink(&fixture.outside, ws.join("outside-link"))?;
    let mut refused = Vec::new();
    for path in ["private", ".ssh", "outside-link", "../outside"] {
        let result = call(client, "open_path", json!({"path": path})).await?;
        refused.push((result.is_error == Some(true), text(&result)));
    }
    fs::remove_file(ws.join("outside-link"))?;
    suite.check(
        "open_path",
        "refuses hidden paths, secrets and links or paths leading outside; nothing reaches the window",
        refused.iter().all(|(error, _)| *error) && asscode_store::opens::pending(&fixture.store).is_empty(),
        refused.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join(" | "),
    );
    let result = call(client, "open_path", json!({"path": "sub", "timeout_secs": 2})).await?;
    suite.check(
        "open_path",
        "says so when the AssCode window is not open (the request is withdrawn)",
        result.is_error == Some(true)
            && text(&result).contains("window is not open")
            && asscode_store::opens::pending(&fixture.store).is_empty(),
        text(&result),
    );
    let result = call(client, "open_path", json!({"path": "sub", "timeout_secs": 2})).await?;
    suite.check(
        "open_path",
        "at most 3 folders per minute",
        result.is_error == Some(true) && text(&result).contains("per minute"),
        text(&result),
    );
    Ok(())
}

/// tell_owner: off until the owner allows it; the window is played by a thread that answers the next message.
pub(super) async fn messages(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let answer = |outcome: asscode_store::announcements::Outcome| {
        let store = fixture.store.clone();
        std::thread::spawn(move || {
            for _ in 0..200 {
                if let Some(message) = asscode_store::announcements::take(&store) {
                    let _ = asscode_store::announcements::finish(&store, &message.id, &outcome);
                    return Some(message);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            None
        })
    };
    let owner = |allow: bool| {
        let store = fixture.store.clone();
        std::thread::spawn(move || {
            for _ in 0..200 {
                if let Some(request) =
                    asscode_store::settings::pending(&store).into_iter().find(|request| request.setting == "announce")
                {
                    if allow {
                        let mut settings = asscode_store::settings::load(&store);
                        settings.announce = true;
                        let _ = asscode_store::settings::save(&store, &settings);
                    }
                    let _ = asscode_store::settings::answer(&store, &request.id);
                    return request.reason;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            String::new()
        })
    };
    let empty = call(client, "tell_owner", json!({"message": " \n "})).await?;
    let long = call(client, "tell_owner", json!({"message": "x".repeat(301)})).await?;
    suite.check(
        "tell_owner",
        "refuses an empty message and one over 300 characters",
        empty.is_error == Some(true) && long.is_error == Some(true),
        format!("{} | {}", text(&empty), text(&long)),
    );
    let asked = owner(false);
    let result = call(client, "tell_owner", json!({"message": "refuse me"})).await?;
    let reason = asked.join().unwrap_or_default();
    suite.check(
        "tell_owner",
        "off by default: the owner is asked with the message, and a no means nothing reaches them",
        result.is_error == Some(true)
            && reason == "refuse me"
            && asscode_store::announcements::take(&fixture.store).is_none(),
        format!("{reason} | {}", text(&result)),
    );
    let asked = owner(true);
    let window = answer(asscode_store::announcements::Outcome { shown: true, spoken: true, error: String::new() });
    let result = call(client, "tell_owner", json!({"message": "Tests\npassed", "speak": true})).await?;
    let (_, message) = (asked.join(), window.join().ok().flatten());
    suite.check(
        "tell_owner",
        "after a yes the window shows and speaks exactly the message",
        text(&result).contains("shown and spoken")
            && message.as_ref().is_some_and(|message| message.text == "Tests passed" && message.speak),
        format!("{message:?} | {}", text(&result)),
    );
    let result = call(client, "tell_owner", json!({"message": "nobody there"})).await?;
    suite.check(
        "tell_owner",
        "says so when no window is open, and the message is withdrawn",
        result.is_error == Some(true)
            && text(&result).contains("window is not open")
            && asscode_store::announcements::take(&fixture.store).is_none(),
        text(&result),
    );
    let result = call(client, "tell_owner", json!({"message": "one too many"})).await?;
    suite.check(
        "tell_owner",
        "at most 3 messages per minute",
        result.is_error == Some(true) && text(&result).contains("per minute"),
        text(&result),
    );
    let mut settings = asscode_store::settings::load(&fixture.store);
    settings.announce = false;
    asscode_store::settings::save(&fixture.store, &settings)?;
    Ok(())
}
