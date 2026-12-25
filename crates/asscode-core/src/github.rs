//! GitHub for the owner: read issues and pull requests, clone, push and open a pull request.
//!
//! Everything here runs for the desktop on the owner's click. No model, job, chat or tool server can reach it, and the
//! sign-in stays with the GitHub CLI (`gh`): AssCode never sees, stores or passes on a token. A push is prepared first
//! (`review`), shown, and then done exactly as shown (`push`), or refused when anything changed in between.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const HOST: &str = "github.com";
/// The diff shown before a push, at most.
const DIFF_LIMIT: usize = 400 * 1024;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub struct GitHub {
    gh: PathBuf,
    /// `https://github.com`, or a folder of bare repositories in tests.
    base: String,
}

/// A repository in the owner's folders that came from GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub path: PathBuf,
    /// `owner/name`.
    pub slug: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub pull_request: bool,
    pub body: String,
}

/// Exactly what a push would do. `push` does this or nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Push {
    pub repo: Local,
    pub account: String,
    pub branch: String,
    pub commit: String,
    /// The branch on GitHub now (None: it does not exist there yet).
    pub remote: Option<String>,
    /// The repository's main branch on GitHub (None: the repository is empty).
    pub default_branch: Option<String>,
    /// `<short id> <author>: <subject>`, newest first. Empty when GitHub already has everything.
    pub commits: Vec<String>,
    pub files: Vec<String>,
    pub warnings: Vec<String>,
    pub diff: String,
}

impl Push {
    /// For people: what goes where, then the changes.
    pub fn describe(&self) -> String {
        let mut text = format!(
            "To: {} · branch {}{}\nAs: {}\nCommit: {}\n",
            self.repo.slug,
            self.branch,
            if self.remote.is_none() { " (new on GitHub)" } else { "" },
            self.account,
            self.commit
        );
        for warning in &self.warnings {
            text.push_str(&format!("\nNote: {warning}\n"));
        }
        if self.commits.is_empty() {
            text.push_str("\nGitHub already has every commit of this branch.\n");
            return text;
        }
        text.push_str(&format!("\n{} commit(s):\n", self.commits.len()));
        self.commits.iter().for_each(|commit| text.push_str(&format!("  {commit}\n")));
        text.push_str(&format!("\n{} file(s):\n", self.files.len()));
        self.files.iter().for_each(|file| text.push_str(&format!("  {file}\n")));
        text.push_str(&format!("\n{}", self.diff));
        text
    }
}

/// `owner/name` as GitHub allows it, and nothing that could be an option or a path.
fn slug_ok(slug: &str) -> bool {
    slug.split('/').count() == 2
        && slug.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && !part.starts_with(['-', '.'])
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
}

/// `owner/name` from what people paste: the name itself, a web address or a clone address.
pub fn slug(address: &str) -> Option<String> {
    let address = address.trim();
    let rest = ["https://github.com/", "http://github.com/", "ssh://git@github.com/", "git@github.com:", "github.com/"]
        .iter()
        .find_map(|start| address.strip_prefix(start))
        .unwrap_or(address);
    let mut parts = rest.trim_end_matches('/').split('/');
    let found = format!("{}/{}", parts.next()?, parts.next()?.trim_end_matches(".git"));
    slug_ok(&found).then_some(found)
}

/// Only what git and gh need. The owner's global git settings stay out: an address rewrite or a hook folder in them
/// would change what was reviewed.
fn environment(command: &mut Command) -> &mut Command {
    command.env_clear().env("PATH", "/usr/local/bin:/usr/bin:/bin");
    for key in [
        "HOME",
        "LANG",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "HTTPS_PROXY",
        "https_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
}

fn output(command: &mut Command, what: &str, input: Option<&[u8]>) -> Result<String> {
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = asscode_sandbox::spawn::spawn(command).with_context(|| format!("could not start {what}"))?;
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        pipe.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let error: String = String::from_utf8_lossy(&out.stderr).trim().chars().take(600).collect();
        bail!("{what}: {}", if error.is_empty() { "failed without saying why" } else { &error });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// Git repositories in `folders` whose `origin` is on GitHub. Looks a few levels down and not inside a repository.
pub fn locals(folders: &[PathBuf]) -> Vec<Local> {
    let mut found = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = folders.iter().map(|folder| (folder.clone(), 0)).collect();
    while let Some((dir, depth)) = pending.pop() {
        if dir.join(".git").exists() {
            let origin = output(
                environment(&mut Command::new("/usr/bin/git")).arg("-C").arg(&dir).args([
                    "config",
                    "--get",
                    "remote.origin.url",
                ]),
                "git",
                None,
            );
            if let Some(slug) = origin.ok().filter(|url| url.contains(HOST)).and_then(|url| slug(&url)) {
                found.push(Local { path: dir, slug });
            }
            continue;
        }
        if depth < 3 {
            pending.extend(
                fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                    .map(|entry| (entry.path(), depth + 1)),
            );
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup();
    found
}

impl GitHub {
    pub fn find() -> Result<Self> {
        let gh = asscode_providers::find_program("gh").context(
            "GitHub needs GitHub's own command-line tool, gh, which is not installed (on Arch and CachyOS: sudo pacman -S github-cli)",
        )?;
        Ok(Self { gh, base: format!("https://{HOST}") })
    }

    fn gh(&self, args: &[&str], input: Option<&[u8]>) -> Result<String> {
        output(environment(&mut Command::new(&self.gh)).args(args), "GitHub", input)
    }

    fn api(&self, path: &str) -> Result<Value> {
        serde_json::from_str(&self.gh(&["api", "--hostname", HOST, path], None)?)
            .context("unreadable answer from GitHub")
    }

    /// Who is signed in, asked of GitHub itself, so an expired sign-in is noticed.
    pub fn account(&self) -> Result<String> {
        match self.api("user") {
            Ok(user) => Ok(user["login"].as_str().context("GitHub did not say who is signed in")?.to_owned()),
            Err(error) => {
                let text = format!("{error:#}");
                if ["auth login", "401", "Bad credentials"].iter().any(|sign| text.contains(sign)) {
                    bail!("not signed in");
                }
                Err(error)
            }
        }
    }

    /// `gh`'s browser sign-in. It prints a one-time code and the page to enter it on, then waits.
    pub fn login(&self) -> Result<std::process::Child> {
        environment(&mut Command::new(&self.gh))
            .args(["auth", "login", "--hostname", HOST, "--git-protocol", "https", "--web", "--skip-ssh-key"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start the GitHub sign-in")
    }

    /// Git in `root` with the GitHub sign-in (through `gh`, for this host only) and without hooks: a hook folder can
    /// lie in the project, where a model can write.
    fn git(&self, root: &Path, args: &[&str]) -> Result<String> {
        let helper = format!("!'{}' auth git-credential", self.gh.display().to_string().replace('\'', r"'\''"));
        output(
            environment(&mut Command::new("/usr/bin/git"))
                .current_dir(root)
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "credential.helper=",
                    "-c",
                    &format!("credential.https://{HOST}.helper={helper}"),
                ])
                .args(args),
            &format!("git {}", args[0]),
            None,
        )
    }

    fn url(&self, slug: &str) -> String {
        format!("{}/{slug}.git", self.base)
    }

    /// The owner's repositories, most recently pushed first.
    pub fn repositories(&self) -> Result<Vec<String>> {
        let list = self.api("user/repos?per_page=100&sort=pushed")?;
        let names = list.as_array().into_iter().flatten().filter_map(|repo| repo["full_name"].as_str());
        Ok(names.filter(|name| slug_ok(name)).map(String::from).collect())
    }

    /// Clone into a new folder in `parent`.
    pub fn clone(&self, address: &str, parent: &Path) -> Result<PathBuf> {
        let slug = slug(address).context("give the repository as owner/name or its GitHub address")?;
        let name = slug.split('/').next_back().expect("owner/name");
        let target = parent.join(name);
        ensure!(!target.exists(), "{} already exists; nothing was cloned", target.display());
        self.git(parent, &["clone", "--no-recurse-submodules", "--", &self.url(&slug), name])?;
        Ok(target)
    }

    /// Open issues and pull requests, most recently changed first.
    pub fn items(&self, slug: &str) -> Result<Vec<Item>> {
        ensure!(slug_ok(slug), "not a GitHub repository name");
        let list = self.api(&format!("repos/{slug}/issues?state=open&sort=updated&per_page=50"))?;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        Ok(list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some(Item {
                    number: item["number"].as_u64()?,
                    title: text(&item["title"]),
                    author: text(&item["user"]["login"]),
                    pull_request: item["pull_request"].is_object(),
                    body: text(&item["body"]),
                })
            })
            .collect())
    }

    /// An issue or pull request with its conversation, as plain text.
    pub fn conversation(&self, slug: &str, item: &Item) -> Result<String> {
        ensure!(slug_ok(slug), "not a GitHub repository name");
        let kind = if item.pull_request { "Pull request" } else { "Issue" };
        let mut text = format!("{kind} #{}: {}\nby {}\n\n{}\n", item.number, item.title, item.author, item.body);
        let comments = self.api(&format!("repos/{slug}/issues/{}/comments?per_page=100", item.number))?;
        for comment in comments.as_array().into_iter().flatten() {
            text.push_str(&format!(
                "\n--- {}:\n{}\n",
                comment["user"]["login"].as_str().unwrap_or("someone"),
                comment["body"].as_str().unwrap_or_default()
            ));
        }
        Ok(text)
    }

    /// The branch's commit on GitHub.
    fn tip(&self, repo: &Local, branch: &str) -> Result<Option<String>> {
        let found =
            self.git(&repo.path, &["ls-remote", "--", &self.url(&repo.slug), &format!("refs/heads/{branch}")])?;
        Ok(found.split_whitespace().next().map(String::from))
    }

    fn default_branch(&self, repo: &Local) -> Result<Option<String>> {
        let found = self.git(&repo.path, &["ls-remote", "--symref", "--", &self.url(&repo.slug), "HEAD"])?;
        Ok(found
            .lines()
            .find_map(|line| line.strip_prefix("ref: refs/heads/")?.split_whitespace().next())
            .map(String::from))
    }

    /// What pushing the repository's current branch would do now. Changes nothing on GitHub.
    pub fn review(&self, repo: &Local) -> Result<Push> {
        ensure!(slug_ok(&repo.slug), "not a GitHub repository name");
        let git = |args: &[&str]| self.git(&repo.path, args);
        let branch = git(&["symbolic-ref", "--short", "HEAD"]).context("the repository is not on a branch")?;
        let commit = git(&["rev-parse", "--verify", "HEAD^{commit}"]).context("the repository has no commits yet")?;
        let account = self.account()?;
        let remote = self.tip(repo, &branch)?;
        let default_branch = self.default_branch(repo)?;
        // For a new branch, what is new is counted from where it left the main branch.
        let from = match (&remote, &default_branch) {
            (Some(tip), _) => Some(tip.clone()),
            (None, Some(main)) => self.tip(repo, main)?,
            (None, None) => None,
        };
        if let Some(from) = &from
            && git(&["cat-file", "-e", &format!("{from}^{{commit}}")]).is_err()
        {
            let source = if remote.is_some() { &branch } else { default_branch.as_ref().expect("has a tip") };
            git(&[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                &self.url(&repo.slug),
                &format!("refs/heads/{source}"),
            ])?;
        }
        if let Some(tip) = &remote {
            ensure!(
                git(&["merge-base", "--is-ancestor", tip, &commit]).is_ok(),
                "GitHub's {branch} has commits that are not here. Pull them first; AssCode never overwrites them."
            );
        }
        let base = match &from {
            Some(from) if remote.is_none() => git(&["merge-base", from, &commit]).unwrap_or_else(|_| EMPTY_TREE.into()),
            Some(from) => from.clone(),
            None => EMPTY_TREE.into(),
        };
        let range = if base == EMPTY_TREE { commit.clone() } else { format!("{base}..{commit}") };
        let lines = |text: String| text.lines().map(String::from).collect::<Vec<_>>();
        let commits = lines(git(&["log", "--no-show-signature", "--format=%h %an: %s", &range, "--"])?);
        let files = lines(git(&["diff", "--no-ext-diff", "--no-renames", "--name-only", &base, &commit, "--"])?);
        let mut diff = git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", &base, &commit, "--"])?;
        let mut warnings = Vec::new();
        let secret: Vec<&str> = files
            .iter()
            .filter(|file| asscode_policy::secrets::looks_secret(Path::new(file)))
            .map(String::as_str)
            .collect();
        if !secret.is_empty() {
            warnings.push(format!("THESE LOOK LIKE SECRETS and would be on GitHub for good: {}", secret.join(", ")));
        }
        if diff.len() > DIFF_LIMIT {
            let end = (0..=DIFF_LIMIT).rev().find(|end| diff.is_char_boundary(*end)).unwrap_or(0);
            warnings
                .push(format!("the changes are {} KiB long; only the first part is shown below", diff.len() / 1024));
            diff.truncate(end);
        }
        let open = git(&["status", "--porcelain"])?.lines().count();
        if open > 0 {
            warnings.push(format!("{open} file(s) with changes that are not committed stay on this computer"));
        }
        Ok(Push { repo: repo.clone(), account, branch, commit, remote, default_branch, commits, files, warnings, diff })
    }

    /// Nothing may differ from what the owner looked at.
    fn unchanged(&self, push: &Push) -> Result<()> {
        let here = self.git(&push.repo.path, &["rev-parse", &format!("refs/heads/{}", push.branch)])?;
        ensure!(here == push.commit, "the branch changed since you looked; prepare the push again");
        ensure!(self.account()? == push.account, "another GitHub account is signed in now; prepare the push again");
        let origin = self.git(&push.repo.path, &["config", "--get", "remote.origin.url"])?;
        ensure!(slug(&origin).as_ref() == Some(&push.repo.slug), "the repository points elsewhere now; prepare again");
        Ok(())
    }

    /// Push exactly the reviewed commit to the reviewed branch. Never forces, never pushes tags.
    pub fn push(&self, push: &Push) -> Result<String> {
        ensure!(!push.commits.is_empty(), "GitHub already has every commit of this branch");
        self.unchanged(push)?;
        ensure!(
            self.tip(&push.repo, &push.branch)? == push.remote,
            "the branch on GitHub changed since you looked; nothing was pushed. Prepare the push again"
        );
        let refs = format!("{}:refs/heads/{}", push.commit, push.branch);
        let sent = self.git(
            &push.repo.path,
            &["push", "--no-follow-tags", "--recurse-submodules=no", "--", &self.url(&push.repo.slug), &refs],
        );
        // GitHub's own answer counts, also when the connection broke on the way.
        match (self.tip(&push.repo, &push.branch), sent) {
            (Ok(Some(tip)), _) if tip == push.commit => Ok(format!(
                "Pushed {} commit(s) to {} · {}. GitHub has {}.",
                push.commits.len(),
                push.repo.slug,
                push.branch,
                &push.commit[..10]
            )),
            (_, Err(error)) => Err(error.context("not pushed")),
            (tip, Ok(_)) => bail!("could not confirm the push (GitHub's branch is at {tip:?}); look on GitHub first"),
        }
    }

    /// Open a pull request for a branch that is on GitHub. Returns its address.
    pub fn pull_request(&self, push: &Push, title: &str, body: &str) -> Result<String> {
        let title = title.trim();
        ensure!(!title.is_empty(), "give the pull request a title");
        let base = push.default_branch.as_deref().context("the repository is empty on GitHub")?;
        ensure!(base != push.branch, "this is the main branch; a pull request needs a branch of its own");
        self.unchanged(push)?;
        ensure!(
            self.tip(&push.repo, &push.branch)?.as_ref() == Some(&push.commit),
            "push the branch first, so the pull request has these commits"
        );
        let request = serde_json::to_vec(&json!({"title": title, "body": body, "head": push.branch, "base": base}))?;
        let path = format!("repos/{}/pulls", push.repo.slug);
        let made = self.gh(&["api", "--hostname", HOST, "--method", "POST", &path, "--input", "-"], Some(&request))?;
        let made: Value = serde_json::from_str(&made).context("unreadable answer from GitHub")?;
        Ok(made["html_url"].as_str().context("GitHub did not give the pull request's address")?.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct World {
        dir: tempfile::TempDir,
        hub: GitHub,
        repo: Local,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        output(
            environment(&mut Command::new("/usr/bin/git"))
                .current_dir(dir)
                .args(["-c", "user.name=Me", "-c", "user.email=me@x", "-c", "init.defaultBranch=main"])
                .args(args),
            "git",
            None,
        )
        .unwrap()
    }

    fn commit(repo: &Path, file: &str, text: &str) {
        fs::write(repo.join(file), text).unwrap();
        git(repo, &["add", file]);
        git(repo, &["commit", "-qm", &format!("change {file}")]);
    }

    /// A folder of bare repositories as "GitHub" and a stand-in for gh that answers from files and notes its input.
    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("hub/me")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        git(&root, &["init", "-q", "--bare", "hub/me/app.git"]);
        let gh = root.join("gh");
        fs::write(
            &gh,
            format!(
                r##"#!/bin/sh
root='{}'
case "$*" in
  *" user") [ -f "$root/out" ] && {{ echo "To get started with GitHub CLI, please run: gh auth login" >&2; exit 4; }}; cat "$root/user" ;;
  *"issues?state"*) echo '[{{"number":7,"title":"Crash","user":{{"login":"ann"}},"body":"It crashes"}},{{"number":8,"title":"Fix","user":{{"login":"bob"}},"body":null,"pull_request":{{}}}}]' ;;
  *"/comments"*) echo '[{{"user":{{"login":"cy"}},"body":"Same here"}}]' ;;
  *"user/repos"*) echo '[{{"full_name":"me/app"}},{{"full_name":"--bad/x"}}]' ;;
  *"--method POST"*) cat > "$root/posted"; echo "$*" >> "$root/posted"; echo '{{"html_url":"https://github.com/me/app/pull/9"}}' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"##,
                root.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("user"), r#"{"login":"me"}"#).unwrap();
        let repo = root.join("work/app");
        git(&root, &["init", "-q", "work/app"]);
        git(&repo, &["remote", "add", "origin", "git@github.com:me/app.git"]);
        commit(&repo, "a.txt", "one\n");
        World {
            hub: GitHub { gh, base: format!("file://{}/hub", root.display()) },
            repo: Local { path: repo, slug: "me/app".into() },
            dir,
        }
    }

    #[test]
    fn addresses_become_owner_and_name_and_nothing_else() {
        for address in [
            "me/app",
            "https://github.com/me/app",
            "https://github.com/me/app.git",
            "git@github.com:me/app.git",
            "github.com/me/app/issues",
        ] {
            assert_eq!(slug(address).as_deref(), Some("me/app"), "{address}");
        }
        for bad in ["app", "--upload-pack=x/y", "me/..", "../x", "me/a b", "https://gitlab.com/me/app", "", "me/"] {
            assert!(slug(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_push_is_exactly_what_was_shown() {
        let w = world();
        let remote = || git(w.dir.path(), &["ls-remote", "hub/me/app.git", "refs/heads/main"]);
        fs::write(w.repo.path.join("draft.txt"), "not committed").unwrap();
        let first = w.hub.review(&w.repo).unwrap();
        assert_eq!((first.branch.as_str(), first.remote.as_ref(), first.commits.len()), ("main", None, 1));
        assert!(first.diff.contains("+one") && !first.diff.contains("not committed"));
        assert!(first.warnings.iter().any(|warning| warning.contains("not committed")));
        assert!(remote().is_empty(), "looking changes nothing");
        assert!(w.hub.push(&first).unwrap().contains("me/app · main"));
        assert!(remote().starts_with(&first.commit));
        assert!(w.hub.review(&w.repo).unwrap().commits.is_empty());

        // Another commit after the review: refused, and not on GitHub.
        commit(&w.repo.path, "b.txt", "two\n");
        let shown = w.hub.review(&w.repo).unwrap();
        commit(&w.repo.path, "c.txt", "three\n");
        assert!(w.hub.push(&shown).unwrap_err().to_string().contains("changed since you looked"));
        assert!(remote().starts_with(&first.commit));
        // Another account, or another repository.
        let shown = w.hub.review(&w.repo).unwrap();
        fs::write(w.dir.path().join("user"), r#"{"login":"other"}"#).unwrap();
        assert!(w.hub.push(&shown).unwrap_err().to_string().contains("another GitHub account"));
        fs::write(w.dir.path().join("user"), r#"{"login":"me"}"#).unwrap();
        git(&w.repo.path, &["remote", "set-url", "origin", "git@github.com:me/other.git"]);
        assert!(w.hub.push(&shown).unwrap_err().to_string().contains("points elsewhere"));
        git(&w.repo.path, &["remote", "set-url", "origin", "git@github.com:me/app.git"]);
        assert!(remote().starts_with(&first.commit));
    }

    #[test]
    fn somebody_elses_commits_are_never_overwritten() {
        let w = world();
        w.hub.push(&w.hub.review(&w.repo).unwrap()).unwrap();
        let other = w.hub.clone("me/app", w.dir.path()).unwrap();
        commit(&w.repo.path, "mine.txt", "mine\n");
        let shown = w.hub.review(&w.repo).unwrap();
        commit(&other, "theirs.txt", "theirs\n");
        git(&other, &["push", "-q", "origin", "HEAD:main"]);
        assert!(w.hub.push(&shown).unwrap_err().to_string().contains("on GitHub changed"));
        assert!(w.hub.review(&w.repo).unwrap_err().to_string().contains("not here"));
        assert!(git(w.dir.path(), &["--git-dir=hub/me/app.git", "show", "main:theirs.txt"]).contains("theirs"));
        assert!(w.hub.clone("me/app", w.dir.path()).unwrap_err().to_string().contains("already exists"));
    }

    #[test]
    fn hooks_do_not_run_and_secrets_are_pointed_out() {
        let w = world();
        let hooks = w.repo.path.join("hooks");
        fs::create_dir(&hooks).unwrap();
        let ran = w.dir.path().join("hook-ran");
        fs::write(hooks.join("pre-push"), format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        fs::set_permissions(hooks.join("pre-push"), fs::Permissions::from_mode(0o755)).unwrap();
        git(&w.repo.path, &["config", "core.hooksPath", "hooks"]);
        commit(&w.repo.path, ".env", "KEY=1\n");
        let shown = w.hub.review(&w.repo).unwrap();
        assert!(shown.warnings[0].contains("LOOK LIKE SECRETS") && shown.warnings[0].contains(".env"));
        w.hub.push(&shown).unwrap();
        assert!(!ran.exists(), "a hook in the project ran");
    }

    #[test]
    fn a_pull_request_needs_its_branch_on_github() {
        let w = world();
        let main = w.hub.review(&w.repo).unwrap();
        w.hub.push(&main).unwrap();
        let main = w.hub.review(&w.repo).unwrap();
        assert!(w.hub.pull_request(&main, "T", "").unwrap_err().to_string().contains("main branch"));
        git(&w.repo.path, &["switch", "-qc", "fix"]);
        commit(&w.repo.path, "fix.txt", "fixed\n");
        let fix = w.hub.review(&w.repo).unwrap();
        assert_eq!((fix.commits.len(), fix.files.as_slice()), (1, ["fix.txt".to_owned()].as_slice()), "from main on");
        assert!(w.hub.pull_request(&fix, "T", "").unwrap_err().to_string().contains("push the branch first"));
        w.hub.push(&fix).unwrap();
        assert!(w.hub.pull_request(&fix, " ", "").is_err());
        assert_eq!(w.hub.pull_request(&fix, "Fix it", "Why").unwrap(), "https://github.com/me/app/pull/9");
        let posted = fs::read_to_string(w.dir.path().join("posted")).unwrap();
        assert!(
            posted.contains(r#""base":"main""#)
                && posted.contains(r#""head":"fix""#)
                && posted.contains("repos/me/app/pulls")
        );
    }

    #[test]
    fn reading_and_the_signed_out_state() {
        let w = world();
        let items = w.hub.items("me/app").unwrap();
        assert_eq!((items[0].number, items[0].pull_request, items[1].pull_request), (7, false, true));
        let text = w.hub.conversation("me/app", &items[0]).unwrap();
        assert!(text.contains("It crashes") && text.contains("--- cy:\nSame here"));
        assert_eq!(w.hub.repositories().unwrap(), ["me/app"]);
        assert_eq!(locals(&[w.dir.path().join("work")]), std::slice::from_ref(&w.repo));
        fs::write(w.dir.path().join("out"), "").unwrap();
        assert_eq!(w.hub.account().unwrap_err().to_string(), "not signed in");
        assert!(w.hub.review(&w.repo).is_err());
    }
}
