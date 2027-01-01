//! Supervisor-side Git operations. The tool policy masks the worktree's .git file.
use anyhow::{Context, Result, ensure};
use asscode_policy::{profile::Profile, secrets};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Serialize, Deserialize)]
pub struct Review {
    repo: PathBuf,
    policy: PathBuf,
    fingerprint: String,
    base: String,
    target: String,
    branch: String,
    head: String,
    /// A revision keeps the original isolated worktree and branch. Older saved
    /// reviews always own the tree under their own attempt.
    #[serde(default)]
    tree: Option<PathBuf>,
}

/// Desktop and CLI undo must both refresh the combined review diff and
/// invalidate old verification. Merged/discarded checkouts stay closed.
pub fn undo_task(store: &Path, key: &str) -> Result<asscode_mcp::changes::UndoReport> {
    let queue = crate::queue::Queue::open(store, false)?;
    let task = queue.list(true)?.into_iter().find(|t| t.key == key).context("unknown task")?;
    ensure!(
        !matches!(task.state.as_str(), "starting" | "running" | "queued"),
        "wait for the job to stop before undoing its changes"
    );
    let attempts = asscode_mcp::changes::task_attempts(store, key);
    let open = asscode_mcp::changes::undo_scope(&attempts);
    ensure!(!open.is_empty(), "no open checkout or changes to undo");
    let report = asscode_mcp::changes::undo_attempts(open)?;
    for dir in open {
        fs::write(dir.join("undo-after-review"), [])?;
        if dir.join("branch.diff").exists() && !dir.join("continued").exists() {
            Review::seal(dir)?;
        }
    }
    Ok(report)
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.name=AssCode",
            "-c",
            "user.email=job@localhost",
            "--literal-pathspecs",
        ])
        .args(args)
        .output()?;
    ensure!(
        out.status.success(),
        "Git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr).chars().take(500).collect::<String>()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().into())
}

fn clean(repo: &Path) -> Result<()> {
    ensure!(
        git(repo, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
        "Conflict: checkout has local changes"
    );
    Ok(())
}

impl Review {
    fn tree(&self, dir: &Path) -> PathBuf {
        self.tree.clone().unwrap_or_else(|| dir.join("tree"))
    }

    fn check_head(&self, tree: &Path) -> Result<()> {
        ensure!(
            !self.head.is_empty()
                && git(tree, &["rev-parse", "HEAD"])? == self.head
                && git(tree, &["symbolic-ref", "HEAD"])? == format!("refs/heads/{}", self.branch),
            "Conflict: reviewed branch changed"
        );
        Ok(())
    }

    fn earlier(attempt: &Path) -> Vec<PathBuf> {
        let Ok(key) = fs::read_to_string(attempt.join("task")) else { return vec![] };
        let Some(store) = attempt.parent().and_then(Path::parent) else { return vec![] };
        asscode_mcp::changes::task_attempts(store, &key)
            .into_iter()
            .take_while(|dir| dir != attempt)
            .filter(|dir| dir.join("isolation.json").exists())
            .collect()
    }

    pub fn start(attempt: &Path, policy: &Path, repo: &Path) -> Result<PathBuf> {
        let (profile, fingerprint) = Profile::load(policy)?;
        let repo = repo.canonicalize()?;
        ensure!(
            profile.contains(&repo)
                && repo.join(".git").symlink_metadata()?.is_dir()
                && !repo.starts_with(attempt)
                && !attempt.starts_with(&repo),
            "select a Git root within a writable folder outside the store"
        );
        let relative = repo.strip_prefix(&profile.workspace)?;
        ensure!(
            !secrets::looks_secret(relative) && !relative.components().any(|c| c.as_os_str() == ".git"),
            "restricted repository"
        );
        let mut hidden = vec![PathBuf::from(".git")];
        for path in profile.hidden.iter().chain(&profile.protected) {
            let path = profile.workspace.join(path);
            ensure!(!repo.starts_with(&path), "repository is hidden or read-only");
            if let Ok(child) = path.strip_prefix(&repo) {
                hidden.push(child.into());
            }
        }
        ensure!(
            profile.sandbox_only.is_empty() || relative.as_os_str().is_empty(),
            "nested isolation cannot safely rebase custom sandbox_only globs"
        );
        let previous = Self::earlier(attempt).pop().filter(|dir| !dir.join("decision").exists());
        let continuing = previous.as_ref().map(|dir| Self::load(dir)).transpose()?;
        let tree = if let (Some(review), Some(dir)) = (&continuing, &previous) {
            ensure!(
                review.repo == repo && review.fingerprint == fingerprint && dir.join("branch.diff").is_file(),
                "Cannot resume: checkout or policy changed, or previous review is incomplete"
            );
            let tree = review.tree(dir);
            clean(&tree)?;
            review.check_head(&tree)?;
            tree
        } else {
            attempt.join("tree")
        };
        let text = |path: &Path| -> Result<String> { Ok(serde_json::to_string(path)?) };
        let scoped = attempt.join("isolated.toml");
        fs::write(
            &scoped,
            format!(
                "version = 1\nworkspace = {}\nhidden = {}\nprotected = {}\nsandbox_only = {}\n",
                text(&tree)?,
                serde_json::to_string(&hidden)?,
                serde_json::to_string(&hidden)?,
                serde_json::to_string(&profile.sandbox_only)?
            ),
        )?;
        if let (Some(mut review), Some(dir)) = (continuing, previous) {
            Profile::load(&scoped)?;
            review.tree = Some(tree);
            review.policy = policy.into();
            asscode_store::storage::write_atomic(&attempt.join("isolation.json"), &serde_json::to_vec(&review)?)?;
            asscode_store::storage::write_atomic(&dir.join("continued"), attempt.as_os_str().as_encoded_bytes())?;
            return Ok(scoped);
        }
        clean(&repo)?;
        let target = git(&repo, &["symbolic-ref", "HEAD"])?;
        let base = git(&repo, &["rev-parse", "HEAD"])?;
        let branch = format!("asscode/{}", &asscode_mcp::changes::sha(attempt.as_os_str().as_encoded_bytes())[..20]);
        git(&repo, &["worktree", "add", "-b", &branch, tree.to_str().context("invalid tree path")?, &base])?;
        let review =
            Self { repo, policy: policy.into(), fingerprint, base, target, branch, head: String::new(), tree: None };
        asscode_store::storage::write_atomic(&attempt.join("isolation.json"), &serde_json::to_vec(&review)?)?;
        Profile::load(&scoped)?;
        Ok(scoped)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(dir.join("isolation.json"))?)?)
    }

    pub fn seal(dir: &Path) -> Result<()> {
        let mut review = Self::load(dir)?;
        let tree = review.tree(dir);
        ensure!(!dir.join("continued").exists(), "checkout has a newer attempt");
        if !review.head.is_empty() {
            review.check_head(&tree)?;
        }
        let mut changes = asscode_mcp::changes::list(&dir.join("undo"))?;
        // Desktop Undo can restore files touched only by an earlier revision.
        if dir.join("undo-after-review").exists() && review.tree.is_some() {
            for parent in Self::earlier(dir).into_iter().rev() {
                if Self::load(&parent)?.branch != review.branch {
                    break;
                }
                changes.extend(asscode_mcp::changes::list(&parent.join("undo"))?);
            }
        }
        let paths = changes.iter().map(|c| c.path.as_str()).collect::<std::collections::BTreeSet<_>>();
        for path in paths {
            let rel = Path::new(path);
            ensure!(
                rel.components().all(|c| matches!(c,std::path::Component::Normal(s) if s!=".git"))
                    && !secrets::is_rules_file(rel)
                    && !secrets::looks_secret(rel),
                "restricted checkpoint"
            );
            if tree.join(path).exists() || !git(&tree, &["ls-files", "--", path])?.is_empty() {
                git(&tree, &["add", "--", path])?;
            }
        }
        if !git(&tree, &["diff", "--cached", "--name-only"])?.is_empty() {
            git(&tree, &["commit", "-m", "AssCode job for owner review"])?;
        }
        clean(&tree)?;
        review.head = git(&tree, &["rev-parse", "HEAD"])?;
        let diff = git(&tree, &["diff", "--no-ext-diff", "--no-textconv", &review.base, &review.head, "--"])?;
        asscode_store::storage::write_atomic(&dir.join("branch.diff"), diff.as_bytes())?;
        asscode_store::storage::write_atomic(&dir.join("isolation.json"), &serde_json::to_vec(&review)?)?;
        Ok(())
    }

    pub fn decide(&self, dir: &Path, merge: bool) -> Result<String> {
        ensure!(!dir.join("continued").exists(), "checkout has a newer attempt");
        ensure!(!dir.join("decision").exists(), "already decided");
        ensure!(Profile::load(&self.policy)?.1 == self.fingerprint, "policy changed; review the checkout manually");
        let tree = self.tree(dir);
        clean(&tree)?;
        self.check_head(&tree)?;
        if merge {
            clean(&self.repo)?;
            ensure!(git(&self.repo, &["symbolic-ref", "HEAD"])? == self.target, "Conflict: destination branch changed");
            let current = git(&self.repo, &["rev-parse", "HEAD"])?;
            let next = if current == self.base {
                self.head.clone()
            } else {
                ensure!(
                    git(&self.repo, &["merge-base", &current, &self.base])? == self.base,
                    "Conflict: destination history changed"
                );
                // Only combine disjoint paths. Never ask a merge driver to resolve competing edits.
                let changed =
                    |rev: &str| git(&self.repo, &["diff", "--no-renames", "--name-only", "-z", &self.base, rev, "--"]);
                let other = changed(&current)?;
                let paths = other.split_terminator('\0').collect::<std::collections::BTreeSet<_>>();
                for path in changed(&self.head)?.split_terminator('\0') {
                    ensure!(!paths.contains(path), "Conflict: both branches changed {path}");
                }
                let tree = git(&self.repo, &["merge-tree", "--write-tree", &current, &self.head])
                    .context("Conflict: could not combine branches safely")?;
                git(
                    &self.repo,
                    &["commit-tree", &tree, "-p", &current, "-p", &self.head, "-m", "Merge reviewed AssCode job"],
                )?
            };
            git(&self.repo, &["merge", "--ff-only", "--no-overwrite-ignore", &next])?;
        }
        let result =
            format!("{} {}. Branch retained for recovery.", if merge { "Merged" } else { "Discarded" }, self.branch);
        asscode_store::storage::write_atomic(&dir.join("decision"), result.as_bytes())?;
        git(&self.repo, &["worktree", "remove", tree.to_str().context("invalid tree")?])?;
        Ok(result)
    }
}

#[test]
fn revision_reuses_only_the_undecided_checkout_and_reviews_the_combined_diff() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("project");
    fs::create_dir(&repo)?;
    git(&repo, &["init"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "base"])?;
    let policy = tmp.path().join("policy");
    fs::write(&policy, format!("version=1\nworkspace={repo:?}"))?;
    let first = tmp.path().join("attempts/1");
    let next = tmp.path().join("attempts/2");
    for (dir, name) in [(&first, "before"), (&next, "after")] {
        fs::create_dir_all(dir)?;
        fs::write(dir.join("task"), "same-job")?;
        let scoped = Review::start(dir, &policy, &repo)?;
        let tree = Profile::load(&scoped)?.0.workspace;
        if dir == &next {
            assert_eq!(fs::read(tree.join("before"))?, b"before");
            assert!(Review::load(&first)?.decide(&first, true).is_err());
        }
        fs::write(tree.join(name), name)?;
        asscode_mcp::changes::record(&dir.join("undo"), Path::new(name), None, name.as_bytes())?;
        Review::seal(dir)?;
        assert!(!repo.join("before").exists());
    }
    let diff = fs::read_to_string(next.join("branch.diff"))?;
    assert!(diff.contains("+before") && diff.contains("+after"));
    Review::load(&next)?.decide(&next, true)?;
    assert!(repo.join("before").is_file() && repo.join("after").is_file());
    Ok(())
}

#[test]
fn undo_after_a_discard_uses_only_the_new_checkout() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = tmp.path().join("store");
    let root = store.as_path();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo)?;
    git(&repo, &["init"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "base"])?;
    let mut queue = crate::queue::Queue::open(root, true)?;
    let policy = root.join("policy");
    fs::write(&policy, format!("version=1\nworkspace={repo:?}"))?;
    queue.add(serde_json::from_value(serde_json::json!({
        "key":"job","title":"Revise","priority":"normal",
        "steps":[{"kind":"provider","provider":"claude","prompt":root.join("prompt"),"timeout_secs":60,
            "policy":policy,"repository":repo}]
    }))?)?;
    for n in 1..=3 {
        if n > 1 {
            queue.change("job", "revise", "Another change")?;
        }
        queue.claim(false)?.context("expected a revision")?;
        let dir = root.join(format!("attempts/{n}"));
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("task"), "job")?;
        let scoped = Review::start(&dir, &policy, &repo)?;
        let tree = Profile::load(&scoped)?.0.workspace;
        let file = format!("version{n}");
        assert!(!tree.join("version1").exists());
        fs::write(tree.join(&file), "update")?;
        let config = serde_json::json!({"store":root,"policy":scoped,"audit":dir.join("tools.jsonl"),"tools":[]});
        fs::write(dir.join("mcp-job.json"), serde_json::to_vec(&config)?)?;
        asscode_mcp::changes::record(&dir.join("undo"), Path::new(&file), None, b"update")?;
        Review::seal(&dir)?;
        assert!(undo_task(root, "job").is_err());
        queue.finish("job", crate::queue::Outcome::Complete, None)?;
        if n == 1 {
            Review::load(&dir)?.decide(&dir, false)?;
        }
    }
    let last = root.join("attempts/3");
    let tree = Review::load(&last)?.tree(&last);
    fs::write(tree.join("version2"), "owner edit")?;
    assert!(undo_task(root, "job").is_err());
    assert_eq!(fs::read(tree.join("version3"))?, b"update");
    fs::write(tree.join("version2"), "update")?;
    let report = undo_task(root, "job")?;
    assert_eq!(report.removed, ["version3", "version2"]);
    assert!(!root.join("attempts/1/undo/1.undone").exists());
    assert!(last.join("undo-after-review").exists());
    assert!(fs::read(last.join("branch.diff"))?.is_empty());
    Review::load(&last)?.decide(&last, true)?;
    assert!(!repo.join("version2").exists() && !repo.join("version3").exists());
    Ok(())
}

#[test]
fn independent_branches_conflict_and_discard() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let repo = root.join("projects/app");
    fs::create_dir_all(&repo)?;
    git(&repo, &["init"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "base"])?;
    let policy = root.join("policy");
    fs::write(&policy, format!("version=1\nworkspace={:?}", root.join("projects")))?;
    let jobs = [root.join("1"), root.join("2"), root.join("3")];
    for (i, dir) in jobs.iter().enumerate() {
        fs::create_dir(dir)?;
        let scoped = Review::start(dir, &policy, &repo)?;
        let (p, _) = Profile::load(&scoped)?;
        assert!(p.hidden.contains(&PathBuf::from(".git")));
        assert!(!p.contains(&repo));
        let bytes = i.to_string();
        let file = if i == 2 { "other" } else { "file" };
        asscode_mcp::changes::record(&dir.join("undo"), Path::new(file), None, bytes.as_bytes())?;
        fs::write(dir.join("tree").join(file), bytes)?;
        Review::seal(dir)?;
        assert!(!repo.join("file").exists());
    }
    Review::load(&jobs[0])?.decide(&jobs[0], true)?;
    Review::load(&jobs[2])?.decide(&jobs[2], true)?;
    assert_eq!(fs::read_to_string(repo.join("other"))?, "2");
    let other = Review::load(&jobs[1])?;
    assert!(other.decide(&jobs[1], true).unwrap_err().to_string().contains("Conflict"));
    other.decide(&jobs[1], false)?;
    assert_eq!(fs::read_to_string(repo.join("file"))?, "0");
    Ok(())
}
