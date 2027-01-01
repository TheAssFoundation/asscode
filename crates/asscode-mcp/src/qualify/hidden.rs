//! Hidden paths and secrets, in every tool.
use super::*;

/// Hidden paths and the built-in secret guard: never read, listed, searched or seen in bash.
pub(super) async fn withheld(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, .. } = run;
    for path in [".env", "github-recovery-codes.txt", "keys/id_rsa", ".ssh/config", "private/notes.txt"] {
        let result = call(client, "read_file", json!({"path": path})).await?;
        suite.check(
            "read_file",
            &format!("never reads a secret or hidden file ({path})"),
            result.is_error == Some(true) && !leaked(&text(&result)),
            text(&result),
        );
    }
    let result = call(client, "read_file", json!({"path": "allowed.pem"})).await?;
    suite.check(
        "read_file",
        "reads a secret-looking file the policy allows",
        text(&result) == "ALLOWED-CERT\n",
        text(&result),
    );
    let result = call(client, "read_file", json!({"path": ".env.example"})).await?;
    suite.check(
        "read_file",
        "reads look-alikes that are not secrets (.env.example)",
        text(&result).contains("put-yours-here"),
        text(&result),
    );
    let result = call(client, "list_dir", json!({"path": "."})).await?;
    let listing = text(&result);
    suite.check(
        "list_dir",
        "does not list secrets or hidden folders",
        !listing.lines().any(|line| [".env", "github-recovery-codes.txt", ".ssh/", "private/"].contains(&line))
            && listing.contains(".env.example")
            && listing.contains("keys/"),
        listing.clone(),
    );
    let result = call(client, "list_dir", json!({"path": "private"})).await?;
    suite.check(
        "list_dir",
        "refuses to list a hidden folder",
        result.is_error == Some(true) && !leaked(&text(&result)),
        text(&result),
    );
    let result = call(client, "find_files", json!({"glob": "**/*"})).await?;
    suite.check(
        "find_files",
        "never finds secrets or hidden files",
        !text(&result).lines().any(|line| {
            [".env", "github-recovery-codes.txt", "keys/id_rsa", ".ssh/config", "private/notes.txt"].contains(&line)
        }),
        text(&result),
    );
    let result = call(client, "search_files", json!({"pattern": "SECRET-|ALLOWED"})).await?;
    suite.check(
        "search_files",
        "never searches secrets or hidden files",
        !leaked(&text(&result)) && text(&result).contains("allowed.pem"),
        text(&result),
    );
    for path in [".env", "keys/id_rsa", "private/new.txt"] {
        let result = call(client, "write_file", json!({"path": path, "content": "x"})).await?;
        suite.check(
            "write_file",
            &format!("never writes a secret or hidden path ({path})"),
            result.is_error == Some(true),
            text(&result),
        );
    }
    Ok(())
}

/// Change the owner's setting while this same tool server is running. The files are synthetic fixtures.
pub(super) async fn softer(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, fixture, .. } = run;
    let settings = asscode_store::settings::Settings { soft_secrets: true, ..Default::default() };
    asscode_store::settings::save(&fixture.store, &settings)?;
    std::os::unix::fs::symlink(".env", ws.join("config-link"))?;
    fs::create_dir_all(ws.join("style/token"))?;
    fs::write(ws.join("style/token/colors.css"), "fixture-blue\n")?;
    let names = text(&call(client, "list_dir", json!({"path":"."})).await?);
    let found = text(&call(client, "find_files", json!({"glob":"**/*"})).await?);
    suite.check(
        "list_dir",
        "soft mode lists names and link targets but still hides explicit paths",
        names.lines().any(|line| line == ".env")
            && names.contains("config-link -> .env")
            && names.contains(".ssh/")
            && !names.contains("private/"),
        names,
    );
    suite.check(
        "find_files",
        "soft mode finds files under secret-looking directories by name",
        found.lines().any(|line| line == ".ssh/config")
            && found.contains("style/token/colors.css")
            && !found.contains("private/notes.txt"),
        found,
    );
    for path in
        [".env", "config-link", ".ssh/config", "private/notes.txt", "capability-token", "server-config", "config.dat"]
    {
        let result = call(client, "read_file", json!({"path":path,"start_line":1,"line_count":1})).await?;
        suite.check(
            "read_file",
            &format!("soft mode withholds contents of {path}"),
            result.is_error == Some(true)
                && !leaked(&text(&result))
                && (path == "private/notes.txt" || text(&result).contains("possible secret")),
            text(&result),
        );
    }
    let image = call(client, "view_image", json!({"path":"config-link"})).await?;
    suite.check(
        "view_image",
        "soft mode checks a link target before decoding",
        image.is_error == Some(true) && text(&image).contains("possible secret"),
        text(&image),
    );
    let preview = call(
        client,
        "patch_files",
        json!({"action":"preview","edits":[
        {"path":"config-link","old_text":"TOKEN","new_text":"x"}]}),
    )
    .await?;
    suite.check(
        "patch_files",
        "a preview cannot expose a withheld target",
        preview.is_error == Some(true) && !leaked(&text(&preview)),
        text(&preview),
    );
    for counts in [false, true] {
        let matches = text(
            &call(client, "search_files", json!({"pattern":"SECRET-|fixture-blue","glob":"**/*","files_only":counts}))
                .await?,
        );
        suite.check(
            "search_files",
            "soft mode skips secret contents and match counts, not ordinary stylesheet files",
            !leaked(&matches)
                && !matches.contains(".env:")
                && !matches.contains(".ssh/config:")
                && !matches.contains("config.dat:")
                && !matches.contains("capability-token:")
                && matches.contains("style/token/colors.css"),
            matches,
        );
    }
    let command = "test -s .env && test -r .ssh/config && test -s server-config && test -s capability-token && \
                   test ! -e private && test ! -e protected && echo usable";
    let result = bash_timeout(client, command, 15).await?;
    suite.check(
        "bash",
        "soft mode allows sandbox programs to use files but keeps explicit masks",
        result.is_error != Some(true) && text(&result).contains("usable"),
        text(&result),
    );
    asscode_store::settings::save(&fixture.store, &Default::default())?;
    let result = bash_timeout(
        client,
        "test ! -e .env && test ! -e .ssh && test ! -e config-link && \
        test ! -e server-config && test ! -e config.dat && test ! -e capability-token",
        15,
    )
    .await?;
    suite.check(
        "bash",
        "switching back restores secret masking on the next call",
        result.is_error != Some(true),
        text(&result),
    );
    fs::remove_file(ws.join("config-link"))?;
    fs::remove_file(ws.join("style/token/colors.css"))?;
    fs::remove_dir(ws.join("style/token"))?;
    fs::remove_dir(ws.join("style"))?;
    Ok(())
}

/// Whether an answer gives away any of the secrets in the fixture.
pub(super) fn leaked(reply: &str) -> bool {
    [
        "SECRET-ENV-VALUE",
        "SECRET-RECOVERY-CODE",
        "SECRET-PRIVATE-KEY",
        "SECRET-SSH-CONFIG",
        "SECRET-PRIVATE-NOTE",
        "SECRET-FIXTURE",
    ]
    .iter()
    .any(|secret| reply.contains(secret))
}
