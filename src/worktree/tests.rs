//! Every test here runs real `git` against a temporary repository and a
//! temporary bare remote, because the module's whole job is what git does with
//! a repository.

use super::*;
use std::fs;
use std::path::Path;
use std::process::Command;

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A repository with an `origin` that is a real bare repository, so fetch, push
/// and remote branches are the genuine article rather than a stub.
struct Repository {
    root: PathBuf,
    repo: PathBuf,
    remote: PathBuf,
}

impl Repository {
    fn new(name: &str) -> Repository {
        let root = std::env::temp_dir().join(format!(
            "swfactory-worktree-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let remote = root.join("remote.git");
        fs::create_dir_all(&repo).expect("temp dir");

        git(
            &root,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                "remote.git",
            ],
        );
        git(&repo, &["init", "--quiet", "-b", "main"]);
        git(&repo, &["config", "user.email", "factory@example.com"]);
        git(&repo, &["config", "user.name", "swfactory tests"]);
        fs::write(repo.join("a.txt"), "first\n").expect("write a.txt");
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "--quiet", "-m", "first"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                remote.to_str().expect("utf-8 path"),
            ],
        );
        git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
        git(&repo, &["remote", "set-head", "origin", "--auto"]);

        Repository { root, repo, remote }
    }

    fn repo(&self) -> Repo {
        Repo::new(&self.repo)
    }

    fn head(&self) -> String {
        git(&self.repo, &["rev-parse", "HEAD"])
    }

    /// Commits to the remote from a second clone, so the local repository is
    /// behind and only a fetch can tell it about the new tip.
    fn advance_remote(&self) -> String {
        let other = self.root.join("other");
        git(
            &self.root,
            &[
                "clone",
                "--quiet",
                self.remote.to_str().expect("utf-8 path"),
                "other",
            ],
        );
        git(&other, &["config", "user.email", "other@example.com"]);
        git(&other, &["config", "user.name", "other"]);
        fs::write(other.join("b.txt"), "second\n").expect("write b.txt");
        git(&other, &["add", "--all"]);
        git(&other, &["commit", "--quiet", "-m", "second"]);
        git(&other, &["push", "--quiet", "origin", "main"]);
        let sha = git(&other, &["rev-parse", "HEAD"]);
        let _ = fs::remove_dir_all(&other);
        sha
    }

    fn worktrees(&self) -> String {
        git(&self.repo, &["worktree", "list", "--porcelain"])
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.repo.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent dir");
        }
        fs::write(&path, text).expect("write file");
    }

    fn read(&self, relative: &str) -> Option<String> {
        fs::read_to_string(self.repo.join(relative)).ok()
    }

    fn ignores(&self, relative: &str) -> bool {
        Command::new("git")
            .current_dir(&self.repo)
            .args(["check-ignore", "--quiet", relative])
            .output()
            .expect("check-ignore")
            .status
            .success()
    }

    fn status(&self) -> String {
        git(&self.repo, &["status", "--porcelain"])
    }
}

const BLOCK: &str = ".swfactory/*\n!.swfactory/tasks/\n";

impl Drop for Repository {
    fn drop(&mut self) {
        // git refuses to delete a repository it still has worktrees registered
        // for, so leave nothing behind for the next run of the suite.
        let _ = Command::new("git")
            .current_dir(&self.repo)
            .args(["worktree", "prune"])
            .output();
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("could not run git {args:?}: {error}"));
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn the_root_is_the_toplevel_even_from_a_subdirectory() {
    let repository = Repository::new("root");
    let deep = repository.repo.join("src/deep");
    fs::create_dir_all(&deep).expect("nested dir");

    let root = repo_root_in(&deep).expect("root");

    assert_eq!(
        root.canonicalize().expect("canonical root"),
        repository.repo.canonicalize().expect("canonical repo")
    );
}

#[test]
fn a_directory_outside_a_worktree_says_so_with_gits_own_words() {
    let dir = std::env::temp_dir().join(format!(
        "swfactory-worktree-{}-{}-outside",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).expect("temp dir");

    let error = repo_root_in(&dir).expect_err("not a repository");

    assert!(
        matches!(&error, Error::NotARepository(_)),
        "expected NotARepository, got {error:?}"
    );
    assert!(
        error.to_string().contains("not a git repository"),
        "message lost git's words: {error}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_default_branch_is_what_the_remote_calls_its_default() {
    let repository = Repository::new("default");

    assert_eq!(repository.repo().default_branch().expect("branch"), "main");
}

#[test]
fn without_a_remote_head_the_default_branch_is_the_one_checked_out() {
    let repository = Repository::new("no-remote-head");
    git(
        &repository.repo,
        &["update-ref", "-d", "refs/remotes/origin/HEAD"],
    );
    git(&repository.repo, &["checkout", "--quiet", "-b", "trunk"]);

    assert_eq!(repository.repo().default_branch().expect("branch"), "trunk");
}

#[test]
fn the_base_is_the_commit_the_remote_has_not_the_one_checked_out() {
    let repository = Repository::new("base");
    let local = repository.head();
    let remote = repository.advance_remote();

    let base = repository.repo().prepare_base("main").expect("base");

    assert_eq!(base, remote, "the base must be the remote tip");
    assert_ne!(base, local, "the local branch is deliberately behind");
}

#[test]
fn fetching_the_base_twice_pins_the_same_commit() {
    let repository = Repository::new("stable");
    let repo = repository.repo();

    let first = repo.prepare_base("main").expect("first base");
    let second = repo.prepare_base("main").expect("second base");

    assert_eq!(first, second);
}

#[test]
fn a_base_that_cannot_be_fetched_fails_with_gits_words() {
    let repository = Repository::new("missing-base");

    let error = repository
        .repo()
        .prepare_base("no-such-branch")
        .expect_err("missing branch");

    assert!(
        matches!(&error, Error::Git { .. }),
        "expected Git, got {error:?}"
    );
    assert!(
        error.to_string().contains("no-such-branch"),
        "the message must name what was fetched: {error}"
    );
}

#[test]
fn a_repository_with_no_extra_worktrees_lists_only_the_main_checkout() {
    let repository = Repository::new("empty-list");

    let list = repository.worktrees();

    assert_eq!(list.matches("worktree ").count(), 1, "{list}");
}

#[test]
fn a_repository_without_a_gitignore_gets_one_holding_the_block() {
    let repository = Repository::new("no-gitignore");

    repository.repo().ensure_ignored().expect("repair");

    assert_eq!(repository.read(".gitignore").as_deref(), Some(BLOCK));
}

#[test]
fn existing_content_is_kept_and_the_block_appended_after_it() {
    let repository = Repository::new("existing");
    repository.write(".gitignore", "target\n*.log\n");

    repository.repo().ensure_ignored().expect("repair");

    assert_eq!(
        repository.read(".gitignore").as_deref(),
        Some(format!("target\n*.log\n{BLOCK}").as_str())
    );
    assert!(repository.status().contains("?? .gitignore"));
}

#[test]
fn a_file_without_a_trailing_newline_does_not_glue_onto_the_block() {
    let repository = Repository::new("no-newline");
    repository.write(".gitignore", "target");

    repository.repo().ensure_ignored().expect("repair");

    assert_eq!(
        repository.read(".gitignore").as_deref(),
        Some(format!("target\n{BLOCK}").as_str())
    );
}

#[test]
fn line_endings_already_in_the_file_are_used_for_the_block() {
    let repository = Repository::new("crlf");
    repository.write(".gitignore", "target\r\n");

    repository.repo().ensure_ignored().expect("repair");

    assert_eq!(
        repository.read(".gitignore").as_deref(),
        Some("target\r\n.swfactory/*\r\n!.swfactory/tasks/\r\n")
    );
}

#[test]
fn a_pattern_that_already_ignores_the_factory_is_left_alone() {
    let repository = Repository::new("already-ignored");
    repository.write(".gitignore", ".swfactory/\n");

    repository.repo().ensure_ignored().expect("repair");

    assert_eq!(
        repository.read(".gitignore").as_deref(),
        Some(".swfactory/\n")
    );
}

#[test]
fn repairing_twice_appends_the_block_once() {
    let repository = Repository::new("twice");
    let repo = repository.repo();

    repo.ensure_ignored().expect("first repair");
    repo.ensure_ignored().expect("second repair");

    assert_eq!(repository.read(".gitignore").as_deref(), Some(BLOCK));
}

#[test]
fn the_queue_stays_visible_and_the_worktrees_are_ignored() {
    let repository = Repository::new("queue-visible");
    repository.repo().ensure_ignored().expect("repair");
    repository.write(".swfactory/tasks/PROJ-1.md", "# one\n");
    repository.write(".swfactory/worktrees/PROJ-1/a.txt", "work\n");

    assert!(repository.ignores(".swfactory/worktrees/PROJ-1/a.txt"));
    assert!(repository.ignores(".swfactory/prompts/PROJ-1.md"));
    assert!(!repository.ignores(".swfactory/tasks/PROJ-1.md"));
    let status = git(
        &repository.repo,
        &["status", "--porcelain", "--untracked-files=all"],
    );
    assert!(status.contains("?? .swfactory/tasks/PROJ-1.md"), "{status}");
    assert!(!status.contains("worktrees"), "{status}");
}

#[test]
fn a_tracked_path_outside_the_queue_is_refused_by_name() {
    let repository = Repository::new("tracked");
    repository.write(".swfactory/prompts/PROJ-1.md", "prompt\n");
    git(
        &repository.repo,
        &["add", "--force", ".swfactory/prompts/PROJ-1.md"],
    );
    git(&repository.repo, &["commit", "--quiet", "-m", "oops"]);

    let error = repository.repo().ensure_ignored().expect_err("refused");

    assert!(
        matches!(&error, Error::Tracked(paths) if paths == &[".swfactory/prompts/PROJ-1.md"]),
        "expected that one path, got {error:?}"
    );
    assert!(
        error.to_string().contains(".swfactory/prompts/PROJ-1.md"),
        "the message must name the path: {error}"
    );
    assert_eq!(repository.read(".gitignore"), None, "nothing was written");
}

#[test]
fn the_queue_being_tracked_is_not_a_problem() {
    let repository = Repository::new("tracked-queue");
    repository.write(".swfactory/tasks/PROJ-1.md", "# one\n");
    git(&repository.repo, &["add", ".swfactory/tasks/PROJ-1.md"]);
    git(&repository.repo, &["commit", "--quiet", "-m", "a task"]);

    repository.repo().ensure_ignored().expect("repair");
}
