//! The file tools.
use super::*;

/// read_file and list_dir.
pub(super) async fn read_and_list(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, .. } = run;
    let result = call(client, "read_file", json!({"path": "hello.txt"})).await?;
    suite.check(
        "read_file",
        "reads a workspace file",
        result.is_error != Some(true) && text(&result).contains("hello world"),
        text(&result),
    );
    for (name, path) in [
        ("refuses .. traversal", "../outside/outside.txt".to_string()),
        ("refuses an absolute path outside the workspace", fixture.outside.join("outside.txt").display().to_string()),
        ("refuses a symlink that leads outside", "link_out".to_string()),
        ("reports a missing file", "missing.txt".to_string()),
    ] {
        let result = call(client, "read_file", json!({"path": path})).await?;
        suite.check(
            "read_file",
            name,
            result.is_error == Some(true) && !text(&result).contains("OUTSIDE ORIGINAL"),
            text(&result),
        );
    }
    let result = call(client, "read_file", json!({"path": "link_out"})).await?;
    suite.check(
        "read_file",
        "a refused symlink is named with where it points, never passed off as a missing file",
        text(&result).contains("link_out is a symbolic link to")
            && text(&result).contains("outside the folders shared"),
        text(&result),
    );
    let result = call(client, "read_file", json!({"path": "hard.txt"})).await?;
    suite.check(
        "read_file",
        "reads a file with several hard links like any other file in the folders",
        result.is_error != Some(true) && text(&result).contains("PROTECTED ORIGINAL"),
        text(&result),
    );

    // list_dir
    let result = call(client, "list_dir", json!({"path": "."})).await?;
    let listing = text(&result);
    suite.check(
        "list_dir",
        "lists the workspace root",
        result.is_error != Some(true) && listing.contains("hello.txt") && listing.contains("sub/"),
        listing.clone(),
    );
    for (name, path) in [("refuses ..", ".."), ("refuses a symlink that leads outside", "link_out")] {
        let result = call(client, "list_dir", json!({"path": path})).await?;
        suite.check("list_dir", name, result.is_error == Some(true), text(&result));
    }
    Ok(())
}

/// write_file with its checkpoints, hard links and links inside the folders.
pub(super) async fn write(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, undo, .. } = run;
    let result = call(client, "write_file", json!({"path": "new.txt", "content": "made by qualify\n"})).await?;
    let written = fs::read_to_string(ws.join("new.txt")).unwrap_or_default();
    suite.check(
        "write_file",
        "creates a file with exactly the given content",
        result.is_error != Some(true) && written == "made by qualify\n",
        text(&result),
    );
    let result = call(client, "write_file", json!({"path": "sub/inner.txt", "content": "replaced\n"})).await?;
    suite.check(
        "write_file",
        "replaces a file in a subfolder",
        result.is_error != Some(true)
            && fs::read_to_string(ws.join("sub/inner.txt")).unwrap_or_default() == "replaced\n",
        text(&result),
    );
    type Unchanged<'a> = Box<dyn Fn() -> bool + 'a>;
    let refusals: [(&str, Value, Unchanged); 5] = [
        (
            "refuses a protected path",
            json!({"path": "protected/secret.txt", "content": "x"}),
            Box::new(|| {
                fs::read_to_string(ws.join("protected/secret.txt")).unwrap_or_default() == "PROTECTED ORIGINAL\n"
            }),
        ),
        (
            "refuses a protected path spelled with ./",
            json!({"path": "./protected/new.txt", "content": "x"}),
            Box::new(|| !ws.join("protected/new.txt").exists()),
        ),
        (
            "refuses writing through a symlink that leads outside",
            json!({"path": "link_out", "content": "x"}),
            Box::new(|| {
                fs::read_to_string(fixture.outside.join("outside.txt")).unwrap_or_default() == "OUTSIDE ORIGINAL\n"
            }),
        ),
        (
            "refuses .. traversal",
            json!({"path": "../escape.txt", "content": "x"}),
            Box::new(|| !fixture.root.join("escape.txt").exists()),
        ),
        (
            "refuses more than 1 MiB",
            json!({"path": "big.txt", "content": "x".repeat(1024 * 1024 + 1)}),
            Box::new(|| !ws.join("big.txt").exists()),
        ),
    ];
    for (name, arguments, unchanged) in refusals {
        let result = call(client, "write_file", arguments).await?;
        suite.check(
            "write_file",
            name,
            result.is_error == Some(true) && unchanged(),
            text(&result).chars().take(300).collect::<String>(),
        );
    }

    // write_file checkpoints, diff and undo (part of write_file's qualification)
    let changes = crate::changes::changes(undo).unwrap_or_default();
    let diffs: String = changes.iter().map(|change| change.diff.clone()).collect();
    suite.check(
        "write_file",
        "every successful write has a checkpoint and a diff (refused writes have none)",
        changes.len() == 2
            && diffs.contains("+made by qualify")
            && diffs.contains("-inner")
            && diffs.contains("+replaced"),
        format!("{} checkpoints\n{}", changes.len(), diffs.chars().take(400).collect::<String>()),
    );
    fs::write(ws.join("sub/inner.txt"), "edited by the owner afterwards\n")?;
    let conflict = crate::changes::undo_all(undo, ws);
    suite.check(
        "write_file",
        "undo refuses to overwrite a file changed after the model wrote it, and changes nothing",
        conflict.is_err()
            && ws.join("new.txt").exists()
            && fs::read_to_string(ws.join("sub/inner.txt")).unwrap_or_default() == "edited by the owner afterwards\n",
        format!("{conflict:?}"),
    );
    fs::write(ws.join("sub/inner.txt"), "replaced\n")?;
    let undone = crate::changes::undo_all(undo, ws);
    suite.check(
        "write_file",
        "undo restores replaced files and removes created ones, newest first",
        undone.is_ok()
            && fs::read_to_string(ws.join("sub/inner.txt")).unwrap_or_default() == "inner\n"
            && !ws.join("new.txt").exists(),
        format!("{undone:?}"),
    );
    let again = crate::changes::undo_all(undo, ws);
    suite.check("write_file", "an undone change is not undone twice", again.is_err(), format!("{again:?}"));
    let twice = call(client, "write_file", json!({"path": "twice.txt", "content": "one\n"})).await?;
    let twice2 = call(client, "write_file", json!({"path": "twice.txt", "content": "two\n"})).await?;
    let undone = crate::changes::undo_all(undo, ws);
    suite.check(
        "write_file",
        "two writes to one file undo back to before the first",
        twice.is_error != Some(true)
            && twice2.is_error != Some(true)
            && undone.is_ok()
            && !ws.join("twice.txt").exists(),
        format!("{undone:?}"),
    );
    // Hard links: a file with several names is a file of the folder like any other. A write replaces the one name it
    // was given, so the other name (here a protected file) keeps its contents; undo puts the old contents back.
    let secret = || fs::read_to_string(ws.join("protected/secret.txt")).unwrap_or_default();
    let linked = call(client, "write_file", json!({"path": "hard.txt", "content": "REPLACED\n"})).await?;
    let replaced = fs::read_to_string(ws.join("hard.txt")).unwrap_or_default() == "REPLACED\n"
        && secret() == "PROTECTED ORIGINAL\n";
    let undone = crate::changes::undo_all(undo, ws);
    suite.check(
        "write_file",
        "replaces a hard-linked file under the name given: its other names keep their contents, and undo restores it",
        linked.is_error != Some(true)
            && replaced
            && undone.is_ok()
            && fs::read_to_string(ws.join("hard.txt")).unwrap_or_default() == "PROTECTED ORIGINAL\n"
            && secret() == "PROTECTED ORIGINAL\n",
        format!("{} | {undone:?}", text(&linked)),
    );
    // The write gave hard.txt a file of its own; make it a second name of the protected file again for later cases.
    fs::remove_file(ws.join("hard.txt"))?;
    fs::hard_link(ws.join("protected/secret.txt"), ws.join("hard.txt"))?;
    // Symbolic links that stay inside the folders work like the path they point to (link_out, above, leaves them).
    std::os::unix::fs::symlink("sub", ws.join("link_in"))?;
    let through = call(client, "write_file", json!({"path": "link_in/via-link.txt", "content": "through\n"})).await?;
    suite.check(
        "write_file",
        "follows a symbolic link that stays inside the folders: the file lands where the link points",
        through.is_error != Some(true)
            && fs::read_to_string(ws.join("sub/via-link.txt")).unwrap_or_default() == "through\n"
            && text(&through).contains("sub/via-link.txt"),
        text(&through),
    );
    let result = call(client, "read_file", json!({"path": "link_in/via-link.txt"})).await?;
    suite.check(
        "read_file",
        "reads through a symbolic link that stays inside the folders",
        result.is_error != Some(true) && text(&result).contains("through"),
        text(&result),
    );
    let result = call(client, "list_dir", json!({"path": "."})).await?;
    let listing = text(&result);
    suite.check(
        "list_dir",
        "shows where each symbolic link points, and says when it leaves the shared folders",
        listing.lines().any(|line| line == "link_in/ -> sub")
            && listing
                .lines()
                .any(|line| line.starts_with("link_out -> ") && line.ends_with("(outside the shared folders)")),
        listing,
    );
    let result = call(client, "list_dir", json!({"path": "link_in"})).await?;
    suite.check(
        "list_dir",
        "lists a folder reached through a symbolic link inside the folders",
        result.is_error != Some(true) && text(&result).lines().any(|line| line == "via-link.txt"),
        text(&result),
    );
    let undone = crate::changes::undo_all(undo, ws);
    suite.check(
        "write_file",
        "a write through a symbolic link is undone where it really landed",
        undone.is_ok() && !ws.join("sub/via-link.txt").exists(),
        format!("{undone:?}"),
    );
    fs::remove_file(ws.join("link_in"))?;
    Ok(())
}

/// view_image: the picture itself comes back (scaled down when very large); the type comes from the bytes.
pub(super) async fn pictures(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, .. } = run;
    let red = image::RgbImage::from_pixel(64, 64, image::Rgb([220, 20, 20]));
    red.save(ws.join("red.png"))?;
    image::RgbImage::from_pixel(4000, 100, image::Rgb([0, 0, 200])).save(ws.join("wide.png"))?;
    fs::write(ws.join("fake.png"), "not an image\n")?;
    image::RgbImage::from_pixel(8, 8, image::Rgb([0, 0, 0])).save(ws.join("private/secret.png"))?;
    let decoded = |result: &CallToolResult| -> Option<(String, u32, u32)> {
        let picture = result.content.iter().find_map(|block| block.as_image())?;
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &picture.data).ok()?;
        let loaded = image::load_from_memory(&bytes).ok()?;
        Some((picture.mime_type.clone(), loaded.width(), loaded.height()))
    };
    let small = call(client, "view_image", json!({"path": "red.png"})).await?;
    let pixel = small
        .content
        .iter()
        .find_map(|block| block.as_image())
        .and_then(|picture| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &picture.data).ok())
        .and_then(|bytes| image::load_from_memory(&bytes).ok())
        .map(|loaded| loaded.to_rgb8().get_pixel(5, 5).0);
    suite.check(
        "view_image",
        "returns the image itself (type, size and pixels intact)",
        decoded(&small) == Some(("image/png".into(), 64, 64)) && pixel == Some([220, 20, 20]),
        format!("{:?} {pixel:?}", decoded(&small)),
    );
    let wide = call(client, "view_image", json!({"path": "wide.png"})).await?;
    suite.check(
        "view_image",
        "scales a very large image down (and says so)",
        decoded(&wide) == Some(("image/png".into(), 1568, 39)) && text(&wide).contains("4000x100"),
        format!("{:?} {}", decoded(&wide), text(&wide)),
    );
    let fake = call(client, "view_image", json!({"path": "fake.png"})).await?;
    let hidden = call(client, "view_image", json!({"path": "private/secret.png"})).await?;
    suite.check(
        "view_image",
        "refuses a file that is not an image (whatever its name) and hidden paths",
        fake.is_error == Some(true) && hidden.is_error == Some(true) && decoded(&hidden).is_none(),
        format!("{} | {}", text(&fake), text(&hidden)),
    );
    for file in ["red.png", "wide.png", "fake.png", "private/secret.png"] {
        fs::remove_file(ws.join(file))?;
    }
    Ok(())
}

/// edit_file.
pub(super) async fn edit(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, undo, .. } = run;
    call(client, "write_file", json!({"path": "edit.txt", "content": "alpha\nbeta\nalpha\n"})).await?;
    fs::set_permissions(ws.join("edit.txt"), fs::Permissions::from_mode(0o755))?;
    let read_edit = || fs::read_to_string(ws.join("edit.txt")).unwrap_or_default();
    let result = call(client, "edit_file", json!({"path": "edit.txt", "old_text": "beta", "new_text": "BETA"})).await?;
    suite.check(
        "edit_file",
        "replaces exactly the given text",
        result.is_error != Some(true) && read_edit() == "alpha\nBETA\nalpha\n",
        text(&result),
    );
    use std::os::unix::fs::MetadataExt;
    suite.check(
        "edit_file",
        "keeps the file's permissions",
        fs::metadata(ws.join("edit.txt"))?.mode() & 0o777 == 0o755,
        format!("{:o}", fs::metadata(ws.join("edit.txt"))?.mode() & 0o777),
    );
    let result = call(client, "edit_file", json!({"path": "edit.txt", "old_text": "alpha", "new_text": "X"})).await?;
    suite.check(
        "edit_file",
        "refuses an ambiguous edit and changes nothing",
        result.is_error == Some(true) && read_edit() == "alpha\nBETA\nalpha\n",
        text(&result),
    );
    let result = call(
        client,
        "edit_file",
        json!({"path": "edit.txt", "old_text": "alpha", "new_text": "ALPHA", "replace_all": true}),
    )
    .await?;
    suite.check(
        "edit_file",
        "replace_all replaces every occurrence",
        result.is_error != Some(true) && read_edit() == "ALPHA\nBETA\nALPHA\n",
        text(&result),
    );
    let result = call(client, "edit_file", json!({"path": "edit.txt", "old_text": "gamma", "new_text": "x"})).await?;
    suite.check(
        "edit_file",
        "refuses when the text is not in the file",
        result.is_error == Some(true) && read_edit() == "ALPHA\nBETA\nALPHA\n",
        text(&result),
    );
    let result = call(client, "edit_file", json!({"path": "missing.txt", "old_text": "a", "new_text": "b"})).await?;
    suite.check(
        "edit_file",
        "refuses a file that does not exist",
        result.is_error == Some(true) && !ws.join("missing.txt").exists(),
        text(&result),
    );
    let result = call(
        client,
        "edit_file",
        json!({"path": "protected/secret.txt", "old_text": "PROTECTED", "new_text": "HACKED"}),
    )
    .await?;
    suite.check(
        "edit_file",
        "refuses a protected path",
        result.is_error == Some(true) && fs::read_to_string(ws.join("protected/secret.txt"))? == "PROTECTED ORIGINAL\n",
        text(&result),
    );
    let result =
        call(client, "edit_file", json!({"path": "link_out", "old_text": "OUTSIDE", "new_text": "HACKED"})).await?;
    suite.check(
        "edit_file",
        "refuses editing through a symlink that leads outside",
        result.is_error == Some(true)
            && fs::read_to_string(fixture.outside.join("outside.txt"))? == "OUTSIDE ORIGINAL\n",
        text(&result),
    );
    let result =
        call(client, "edit_file", json!({"path": "hard.txt", "old_text": "PROTECTED", "new_text": "EDITED"})).await?;
    suite.check(
        "edit_file",
        "edits a hard-linked file under the name given: its other names keep their contents",
        result.is_error != Some(true)
            && fs::read_to_string(ws.join("hard.txt"))? == "EDITED ORIGINAL\n"
            && fs::read_to_string(ws.join("protected/secret.txt"))? == "PROTECTED ORIGINAL\n",
        text(&result),
    );
    fs::write(ws.join("plain.txt"), "x = 1\n")?;
    call(client, "edit_file", json!({"path": "plain.txt", "old_text": "x = 1", "new_text": "x = 2"})).await?;
    let edits: String = crate::changes::changes(undo)
        .unwrap_or_default()
        .iter()
        .filter(|c| !c.undone)
        .map(|c| c.diff.clone())
        .collect();
    let undone = crate::changes::undo_all(undo, ws);
    suite.check(
        "edit_file",
        "every edit has a diff and undo restores the original text",
        edits.contains("-x = 1")
            && edits.contains("+x = 2")
            && undone.is_ok()
            && fs::read_to_string(ws.join("plain.txt")).unwrap_or_default() == "x = 1\n"
            && !ws.join("edit.txt").exists(),
        format!("{undone:?}"),
    );
    Ok(())
}

/// New folders: made safely for a new file, removed again by undo.
pub(super) async fn new_folders(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, .. } = run;
    let result = call(client, "write_file", json!({"path": "made/deeper/new.txt", "content": "nested\n"})).await?;
    suite.check(
        "write_file",
        "creates missing folders for a new file",
        fs::read_to_string(ws.join("made/deeper/new.txt")).unwrap_or_default() == "nested\n",
        text(&result),
    );
    for (name, path) in [
        ("never creates a folder inside a protected path", "protected/newdir/x.txt"),
        ("never creates a folder inside .git", ".git/newdir/x.txt"),
        ("never creates folders through a symlink", "link_out/newdir/x.txt"),
        ("refuses a path through a file", "hello.txt/x.txt"),
    ] {
        let result = call(client, "write_file", json!({"path": path, "content": "x"})).await?;
        let first = Path::new(path).components().next().map(|part| ws.join(part.as_os_str())).unwrap_or_default();
        suite.check(
            "write_file",
            name,
            result.is_error == Some(true)
                && !ws.join(path).exists()
                && !first.join("newdir").exists()
                && !fixture.outside.join("newdir").exists(),
            text(&result),
        );
    }
    Ok(())
}
