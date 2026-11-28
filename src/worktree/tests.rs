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

fn created(repository: &Repository, id: &str) -> Created {
    let base = repository.head();
    repository
        .repo()
        .create(id, &base)
        .unwrap_or_else(|error| panic!("create {id}: {error}"))
}

#[test]
fn a_new_task_gets_the_first_attempt_branch_and_a_worktree_at_the_base() {
    let repository = Repository::new("create");
    let base = repository.head();

    let attempt = repository.repo().create("PROJ-1", &base).expect("create");

    assert_eq!(attempt.branch, "factory/PROJ-1");
    assert_eq!(
        attempt.path,
        repository.repo.join(".swfactory/worktrees/PROJ-1")
    );
    assert!(!attempt.recovered);
    assert_eq!(git(&attempt.path, &["rev-parse", "HEAD"]), base);
    assert_eq!(
        git(&attempt.path, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "factory/PROJ-1"
    );
    assert_eq!(git(&attempt.path, &["status", "--porcelain"]), "");
}

#[test]
fn a_local_branch_already_taken_moves_the_attempt_to_two() {
    let repository = Repository::new("local-taken");
    git(&repository.repo, &["branch", "factory/PROJ-1"]);

    let attempt = created(&repository, "PROJ-1");

    assert_eq!(attempt.branch, "factory/PROJ-1-2");
}

#[test]
fn a_branch_only_the_remote_has_is_skipped_as_well() {
    let repository = Repository::new("remote-taken");
    git(&repository.repo, &["branch", "factory/PROJ-1"]);
    git(
        &repository.repo,
        &["push", "--quiet", "origin", "factory/PROJ-1"],
    );
    git(
        &repository.repo,
        &["branch", "--delete", "--force", "factory/PROJ-1"],
    );

    let attempt = created(&repository, "PROJ-1");

    assert_eq!(
        attempt.branch, "factory/PROJ-1-2",
        "the remote's branch still owns attempt one"
    );
}

#[test]
fn the_remote_is_asked_once_per_repository_not_once_per_task() {
    let repository = Repository::new("one-listing");
    let repo = repository.repo();
    let base = repository.head();
    repo.create("PROJ-1", &base).expect("first");
    git(&repository.repo, &["remote", "remove", "origin"]);

    repo.create("PROJ-2", &base)
        .expect("a second create must not need the remote again");

    assert_eq!(
        git(
            &repository.repo,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/factory"
            ]
        ),
        "factory/PROJ-1\nfactory/PROJ-2"
    );
}

#[test]
fn a_worktree_a_killed_run_left_behind_is_repaired_and_reported() {
    let repository = Repository::new("killed");
    let repo = repository.repo();
    let base = repository.head();
    let first = repo.create("PROJ-1", &base).expect("first attempt");
    fs::write(first.path.join("half.txt"), "unfinished\n").expect("half-written file");

    // Nothing removes `first`: this is the state a SIGKILL leaves.
    let second = repo.create("PROJ-1", &base).expect("retry");

    assert!(second.recovered, "the retry must know it cleared a tree");
    assert_eq!(second.branch, "factory/PROJ-1-2");
    assert_eq!(second.path, first.path);
    assert!(
        !second.path.join("half.txt").exists(),
        "the killed run's edits are gone"
    );
    assert_eq!(git(&second.path, &["status", "--porcelain"]), "");
}

#[test]
fn a_directory_git_never_registered_is_repaired_too() {
    let repository = Repository::new("orphan-dir");
    let stale = repository.repo.join(".swfactory/worktrees/PROJ-9");
    fs::create_dir_all(&stale).expect("stale tree");
    fs::write(stale.join("junk.txt"), "junk\n").expect("junk");

    let attempt = created(&repository, "PROJ-9");

    assert!(attempt.recovered);
    assert!(!stale.join("junk.txt").exists());
}

#[test]
fn a_task_id_that_would_escape_the_worktree_directory_is_refused() {
    let repository = Repository::new("bad-ids");
    let repo = repository.repo();
    let base = repository.head();

    for id in ["", "..", ".hidden", "a/b", "a b"] {
        let error = repo.create(id, &base).expect_err("refused");
        assert!(
            matches!(&error, Error::BadId(bad) if bad == id),
            "{id:?} gave {error:?}"
        );
    }
}

#[test]
fn cleanup_removes_the_worktree_and_its_branch() {
    let repository = Repository::new("cleanup");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");

    repo.remove(&attempt.path, &attempt.branch, false)
        .expect("cleanup");

    assert!(!attempt.path.exists());
    assert_eq!(
        git(&repository.repo, &["branch", "--list", "factory/PROJ-1"]),
        ""
    );
    assert_eq!(repository.worktrees().matches("worktree ").count(), 1);
}

#[test]
fn cleanup_that_keeps_the_branch_leaves_the_working_copy_of_the_edits() {
    let repository = Repository::new("keep-branch");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");
    fs::write(attempt.path.join("b.txt"), "wip\n").expect("write");
    git(&attempt.path, &["add", "--all"]);
    git(
        &attempt.path,
        &["commit", "--quiet", "-m", "wip: unfinished"],
    );

    repo.remove(&attempt.path, &attempt.branch, true)
        .expect("cleanup");

    assert!(!attempt.path.exists());
    assert_eq!(
        git(&repository.repo, &["branch", "--list", "factory/PROJ-1"]),
        "factory/PROJ-1"
    );
}

#[test]
fn cleanup_twice_is_not_an_error() {
    let repository = Repository::new("cleanup-twice");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");

    repo.remove(&attempt.path, &attempt.branch, false)
        .expect("first cleanup");
    repo.remove(&attempt.path, &attempt.branch, false)
        .expect("second cleanup");
}

#[test]
fn an_untouched_worktree_has_no_changes_and_an_edited_one_does() {
    let repository = Repository::new("changes");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");

    assert!(!repo.has_changes(&attempt.path).expect("fresh"));

    fs::write(attempt.path.join("a.txt"), "edited\n").expect("edit");

    assert!(repo.has_changes(&attempt.path).expect("edited"));
}

#[test]
fn pushing_the_branch_reaches_the_remote() {
    let repository = Repository::new("push");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");
    fs::write(attempt.path.join("b.txt"), "work\n").expect("write");
    git(&attempt.path, &["add", "--all"]);
    git(&attempt.path, &["commit", "--quiet", "-m", "work"]);

    repo.push(&attempt.branch).expect("push");

    assert_eq!(
        git(
            &repository.remote,
            &["rev-parse", "refs/heads/factory/PROJ-1"]
        ),
        git(&attempt.path, &["rev-parse", "HEAD"])
    );
}

#[test]
fn a_push_the_remote_refuses_is_returned_as_gits_words() {
    let repository = Repository::new("push-refused");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");
    git(&repository.repo, &["remote", "remove", "origin"]);

    let error = repo.push(&attempt.branch).expect_err("no remote");

    assert!(matches!(&error, Error::Git { .. }), "{error:?}");
    assert!(error.to_string().contains("origin"), "{error}");
}

#[test]
fn two_creates_at_once_both_succeed() {
    let repository = Repository::new("concurrent");
    let base = repository.head();

    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            let repo = Repo::new(&repository.repo);
            repo.create("PROJ-1", &base)
        });
        let second = scope.spawn(|| {
            let repo = Repo::new(&repository.repo);
            repo.create("PROJ-2", &base)
        });
        for result in [
            first.join().expect("thread"),
            second.join().expect("thread"),
        ] {
            let attempt = result.unwrap_or_else(|error| panic!("create: {error}"));
            assert!(attempt.path.join("a.txt").exists());
        }
    });

    assert_eq!(repository.worktrees().matches("worktree ").count(), 3);
}

#[test]
fn concurrent_creates_all_succeed_and_leave_the_repository_consistent() {
    let repository = Repository::new("concurrent-many");
    let base = repository.head();
    let repo_path = repository.repo.clone();

    std::thread::scope(|scope| {
        for thread in 0..6u32 {
            let repo_path = repo_path.clone();
            let base = base.clone();
            scope.spawn(move || {
                for round in 0..4u32 {
                    let repo = Repo::new(&repo_path);
                    let attempt = repo
                        .create(&format!("T{thread}R{round}"), &base)
                        .unwrap_or_else(|error| panic!("create T{thread}R{round}: {error}"));
                    assert_eq!(attempt.branch, format!("factory/T{thread}R{round}"));
                    assert!(attempt.path.join("a.txt").exists());
                }
            });
        }
    });

    assert_eq!(repository.worktrees().matches("worktree ").count(), 25);
    let branches = git(
        &repository.repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/factory",
        ],
    );
    assert_eq!(branches.lines().count(), 24, "{branches}");
}

#[test]
fn a_commit_records_every_change_and_returns_its_sha() {
    let repository = Repository::new("commit");
    let repo = repository.repo();
    let attempt = created(&repository, "PROJ-1");
    fs::write(attempt.path.join("a.txt"), "edited\n").expect("edit");
    fs::write(attempt.path.join("b.txt"), "new\n").expect("new file");

    let sha = repo
        .commit(&attempt.path, "the change the task asked for")
        .expect("commit");

    assert_eq!(sha, git(&attempt.path, &["rev-parse", "HEAD"]));
    assert_ne!(sha, repository.head());
    assert_eq!(git(&attempt.path, &["status", "--porcelain"]), "");
    let files = git(&attempt.path, &["show", "--name-only", "--format=", &sha]);
    assert_eq!(files, "a.txt\nb.txt");
}

#[test]
fn committing_an_untouched_worktree_fails_with_gits_own_words() {
    let repository = Repository::new("commit-nothing");
    let attempt = created(&repository, "PROJ-1");

    let error = repository
        .repo()
        .commit(&attempt.path, "nothing to see")
        .expect_err("nothing staged");

    assert!(matches!(&error, Error::Git { .. }), "{error:?}");
    assert!(error.to_string().contains("nothing"), "{error}");
}

#[test]
fn the_diff_is_the_change_between_the_base_and_the_branch() {
    let repository = Repository::new("diff");
    let repo = repository.repo();
    let base = repository.head();
    let attempt = created(&repository, "PROJ-1");
    fs::write(attempt.path.join("a.txt"), "edited\n").expect("edit");
    fs::write(attempt.path.join("b.txt"), "second\n").expect("new file");
    repo.commit(&attempt.path, "work").expect("commit");

    let diff = repo.diff(&attempt.branch, &base, DIFF_LINES).expect("diff");

    assert!(!diff.truncated);
    assert!(diff.stat.contains("a.txt"), "{}", diff.stat);
    assert!(diff.stat.contains("b.txt"), "{}", diff.stat);
    assert!(diff.patch.contains("+second"), "{}", diff.patch);
    assert!(diff.patch.contains("-first"), "{}", diff.patch);
}

#[test]
fn an_attempt_that_committed_nothing_differs_nowhere() {
    let repository = Repository::new("diff-empty");
    let repo = repository.repo();
    let base = repository.head();
    let attempt = created(&repository, "PROJ-1");
    fs::write(attempt.path.join("a.txt"), "not committed\n").expect("edit");

    let diff = repo.diff(&attempt.branch, &base, DIFF_LINES).expect("diff");

    assert!(!diff.truncated);
    assert_eq!(diff.stat, "");
    assert_eq!(
        diff.patch, "",
        "the diff is what was committed, not what sits in the tree"
    );
}

#[test]
fn a_diff_longer_than_the_limit_is_cut_and_says_where_the_rest_is() {
    let repository = Repository::new("diff-long");
    let repo = repository.repo();
    let base = repository.head();
    let attempt = created(&repository, "PROJ-1");
    let body: String = (1..=60).map(|line| format!("line {line}\n")).collect();
    fs::write(attempt.path.join("long.txt"), body).expect("write");
    repo.commit(&attempt.path, "a long one").expect("commit");

    let diff = repo.diff(&attempt.branch, &base, 10).expect("diff");

    assert!(diff.truncated);
    assert!(diff.patch.lines().count() <= 10 + 2, "{}", diff.patch);
    assert!(diff.patch.contains("+line 1"), "{}", diff.patch);
    assert!(!diff.patch.contains("+line 60"), "{}", diff.patch);
    assert!(
        diff.patch.contains("git diff") && diff.patch.contains(&attempt.branch),
        "the notice must say how to see the rest: {}",
        diff.patch
    );
    assert!(diff.stat.contains("long.txt"), "the stat is never cut");
}
