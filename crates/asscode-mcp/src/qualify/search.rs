//! Finding files and text.
use super::*;

/// list_commands and find_files.
pub(super) async fn find(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, .. } = run;
    let result = call(client, "list_commands", json!({})).await?;
    let commands = text(&result);
    suite.check(
        "list_commands",
        "lists registered commands and which need approval",
        commands.contains("echo_ok") && commands.contains("echo_gated") && commands.contains("needs approval"),
        commands,
    );

    // find_files
    let result = call(client, "find_files", json!({"glob": "**/*.txt"})).await?;
    let found = text(&result);
    suite.check(
        "find_files",
        "finds files by glob in folders",
        result.is_error != Some(true)
            && found.lines().any(|line| line == "hello.txt")
            && found.lines().any(|line| line == "sub/inner.txt"),
        found.clone(),
    );
    suite.check(
        "find_files",
        "never lists a symlink or what it points to",
        !found.contains("link_out") && !found.contains("outside"),
        found,
    );
    for (name, glob) in
        [("refuses ..", "../*"), ("refuses an absolute glob", "/etc/*"), ("reports an invalid glob", "[")]
    {
        let result = call(client, "find_files", json!({"glob": glob})).await?;
        suite.check("find_files", name, result.is_error == Some(true), text(&result));
    }
    Ok(())
}

/// search_files: matches, pages, and what it skips.
pub(super) async fn search(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, ws, .. } = run;
    let result = call(client, "search_files", json!({"pattern": "hel+o"})).await?;
    suite.check(
        "search_files",
        "finds a regex match with its path and line number",
        result.is_error != Some(true) && text(&result).contains("hello.txt:1: hello world"),
        text(&result),
    );
    let result = call(client, "search_files", json!({"pattern": "OUTSIDE ORIGINAL"})).await?;
    suite.check(
        "search_files",
        "never searches through a symlink leading outside",
        text(&result) == "no matches",
        text(&result),
    );
    let result = call(client, "search_files", json!({"pattern": "inner", "glob": "sub/*.txt"})).await?;
    suite.check(
        "search_files",
        "a glob limits the files searched",
        text(&result).lines().all(|line| line.starts_with("sub/")) && text(&result).contains("sub/inner.txt"),
        text(&result),
    );
    let result = call(client, "search_files", json!({"pattern": "PROTECTED ORIGINAL", "glob": "hard.txt"})).await?;
    suite.check(
        "search_files",
        "searches a file with several hard links like any other file",
        text(&result).contains("hard.txt:1:"),
        text(&result),
    );
    let result = call(client, "search_files", json!({"pattern": "("})).await?;
    suite.check("search_files", "reports an invalid regular expression", result.is_error == Some(true), text(&result));
    let result = call(client, "search_files", json!({"pattern": "x", "glob": "../*"})).await?;
    suite.check("search_files", "refuses a glob with ..", result.is_error == Some(true), text(&result));
    // Long results come in pages (same order every time), never as one huge answer; build folders are skipped.
    fs::create_dir_all(ws.join("paging"))?;
    fs::write(ws.join("paging/many.txt"), (1..=250).map(|n| format!("needle {n:03}\n")).collect::<String>())?;
    let first =
        call(client, "search_files", json!({"pattern": "needle", "glob": "paging/*", "max_results": 100})).await?;
    let second = call(
        client,
        "search_files",
        json!({"pattern": "needle", "glob": "paging/*", "max_results": 100, "offset": 100}),
    )
    .await?;
    let lines = |result: &CallToolResult| {
        text(result).lines().filter(|line| line.contains(": needle")).map(String::from).collect::<Vec<_>>()
    };
    let (one, two) = (lines(&first), lines(&second));
    suite.check(
        "search_files",
        "pages through a long result with max_results and offset (no gaps, no repeats)",
        one.len() == 100
            && two.len() == 100
            && one[0].ends_with("needle 001")
            && two[0].ends_with("needle 101")
            && two[99].ends_with("needle 200")
            && text(&first).contains("offset=100"),
        format!("{:?} .. {:?} | {:?} .. {:?}", one.first(), one.last(), two.first(), two.last()),
    );
    let files =
        call(client, "search_files", json!({"pattern": "needle", "glob": "paging/*", "files_only": true})).await?;
    suite.check(
        "search_files",
        "files_only lists matching files with their counts",
        text(&files).trim() == "paging/many.txt (250 matching lines)",
        text(&files),
    );
    let part = call(client, "read_file", json!({"path":"paging/many.txt","start_line":198,"line_count":2})).await?;
    suite.check("read_file", "reads a one-based range", text(&part) == "needle 198\nneedle 199\n", text(&part));
    fs::write(
        ws.join("paging/wide.txt"),
        (0..500).map(|n| format!("wide {n} {}\n", "w".repeat(290))).collect::<String>(),
    )?;
    let wide =
        call(client, "search_files", json!({"pattern": "wide", "glob": "paging/wide.txt", "max_results": 500})).await?;
    suite.check(
        "search_files",
        "never returns more than 24,000 characters (and says where to continue)",
        text(&wide).len() <= 24_500 && text(&wide).contains("continue with offset="),
        format!("{} characters", text(&wide).len()),
    );
    fs::create_dir_all(ws.join("node_modules/pkg"))?;
    fs::write(ws.join("node_modules/pkg/index.js"), "needle-in-deps\n")?;
    let skipped = call(client, "search_files", json!({"pattern": "needle-in-deps"})).await?;
    let asked = call(client, "search_files", json!({"pattern": "needle-in-deps", "glob": "node_modules/**"})).await?;
    let found_deps = call(client, "find_files", json!({"glob": "**/index.js"})).await?;
    suite.check(
        "search_files",
        "skips dependencies and build output unless the glob names them",
        text(&skipped) == "no matches"
            && text(&asked).contains("node_modules/pkg/index.js:1")
            && text(&found_deps) == "no files match",
        format!("{} | {} | {}", text(&skipped), text(&asked), text(&found_deps)),
    );
    fs::remove_dir_all(ws.join("paging"))?;
    fs::remove_dir_all(ws.join("node_modules"))?;
    Ok(())
}
