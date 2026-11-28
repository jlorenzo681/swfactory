//! Spec: src/worktree/SPEC.md — the only module that mutates a repository.
//!
//! One mutex serializes every `git` invocation in the process, and one `Repo`
//! answers the questions the run asks about it: what the base commit is, which
//! branch an attempt gets, and where its worktree lives.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Every git call in the process runs under this lock. Concurrent worktree
/// creation, commits and removal in one repository contend on `index.lock` and
/// fail with an error nobody can read; serializing them is cheaper than
/// retrying, and concurrency is over tasks rather than over git.
static GIT: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub enum Error {
    Git {
        command: String,
        status: Option<i32>,
        stderr: String,
    },
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    NotARepository(String),
    Malformed(String),
    Tracked(Vec<String>),
    BadId(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Git {
                command,
                status,
                stderr,
            } => {
                if stderr.is_empty() {
                    match status {
                        Some(code) => write!(f, "git {command} exited {code} with no message"),
                        None => write!(f, "could not run git {command}"),
                    }
                } else {
                    write!(f, "git {command}: {stderr}")
                }
            }
            Error::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Error::NotARepository(stderr) => {
                if stderr.is_empty() {
                    write!(f, "not inside a git worktree")
                } else {
                    write!(f, "not inside a git worktree: {stderr}")
                }
            }
            Error::Malformed(message) => write!(f, "unexpected git output: {message}"),
            Error::BadId(id) => write!(
                f,
                "task id \"{id}\" cannot name a worktree: it may only contain letters, digits, \
                 '.', '_' and '-', and must not be a directory of its own"
            ),
            Error::Tracked(paths) => write!(
                f,
                "git already tracks {}, which must be ignored; swfactory will not remove files from the index",
                paths.join(", ")
            ),
        }
    }
}

/// What `ensure_ignored` appends. Two lines rather than five: the wildcard
/// covers whatever the directory grows later (`worktrees/`, `lock`, `prompts/`)
/// and the single negation keeps the queue tracked, which is the one thing that
/// must be committed.
const IGNORED_BLOCK: [&str; 2] = [".swfactory/*", "!.swfactory/tasks/"];

/// Every path under `.swfactory/` a run writes, other than the queue. All of
/// them have to be ignored; probing each means a `.gitignore` that ignores one
/// of them by hand still gets repaired for the others.
const IGNORED_PATHS: [&str; 3] = ["worktrees", "lock", "prompts"];

fn io(path: &Path, error: std::io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        error,
    }
}

/// What one finished git process produced. Kept intact rather than reduced to
/// an error, because some calls are allowed to fail (`worktree prune` on a
/// repository that never had one) and the rest report git's stderr verbatim.
struct Ran {
    command: String,
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn succeeded(&self) -> bool {
        self.status == Some(0)
    }

    /// The trimmed stdout, or git's own failure.
    fn ok(self) -> Result<String, Error> {
        if self.succeeded() {
            Ok(self.stdout.trim().to_owned())
        } else {
            Err(self.into_error())
        }
    }

    fn into_error(self) -> Error {
        Error::Git {
            command: self.command,
            status: self.status,
            stderr: self.stderr.trim().to_owned(),
        }
    }
}

fn spawn(dir: Option<&Path>, args: &[&str]) -> Result<Ran, Error> {
    let _guard = GIT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let output = command.args(args).output().map_err(|error| Error::Git {
        command: args.join(" "),
        status: None,
        stderr: error.to_string(),
    })?;
    Ok(Ran {
        command: args.join(" "),
        status: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    spawn(Some(dir), args)?.ok()
}

/// The repository a command acts on: `git rev-parse --show-toplevel` from the
/// current directory. Running `swfactory status` in a subdirectory acts on the
/// whole repository, and outside a worktree this is the cheapest failure.
pub fn repo_root() -> Result<PathBuf, Error> {
    let cwd = std::env::current_dir().map_err(|error| io(Path::new("."), error))?;
    repo_root_in(&cwd)
}

fn repo_root_in(dir: &Path) -> Result<PathBuf, Error> {
    let ran = spawn(Some(dir), &["rev-parse", "--show-toplevel"])?;
    if !ran.succeeded() {
        return Err(Error::NotARepository(ran.stderr.trim().to_owned()));
    }
    let text = ran.stdout.trim();
    if text.is_empty() {
        return Err(Error::NotARepository(String::new()));
    }
    Ok(PathBuf::from(text))
}

/// How much of a task's diff a report carries before it is cut. Enough for an
/// ordinary task's whole change, short enough to read in a terminal; anything
/// longer belongs on the branch, where `git diff` shows all of it.
pub const DIFF_LINES: usize = 400;

/// Where a task's worktree lives, relative to the repository root.
pub const WORKTREES: &str = ".swfactory/worktrees";

/// What `create` produced: where the attempt works, which branch it owns, and
/// whether it had to clear a tree a killed run left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub path: PathBuf,
    pub branch: String,
    pub recovered: bool,
}

/// A task's change, as a report reads it: the summary of what moved and the
/// patch itself, possibly cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub stat: String,
    pub patch: String,
    pub truncated: bool,
}

/// One repository, opened once per run and shared by the task threads.
#[derive(Debug)]
pub struct Repo {
    root: PathBuf,
    /// The remote's factory branches, asked for once per run. Local branches are
    /// read fresh on every `create`, because the run itself keeps creating and
    /// deleting them; the remote's do not move during a run.
    remote_branches: Mutex<Option<Vec<String>>>,
}

impl Repo {
    pub fn new(root: impl Into<PathBuf>) -> Repo {
        Repo {
            root: root.into(),
            remote_branches: Mutex::new(None),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The branch `init` offers as `base_branch`: what the remote calls its
    /// default, then whatever this checkout is on, then `main`.
    pub fn default_branch(&self) -> Result<String, Error> {
        if let Some(branch) = self.remote_default()? {
            return Ok(branch);
        }
        if let Ok(name) = git(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])
            && !name.is_empty()
            && name != "HEAD"
        {
            return Ok(name.to_owned());
        }
        Ok("main".to_owned())
    }

    /// `refs/remotes/origin/HEAD` is a symbolic ref, and `symbolic-ref` happily
    /// reads one whose target has been deleted — so the target has to exist
    /// before the name is believed.
    fn remote_default(&self) -> Result<Option<String>, Error> {
        let ran = spawn(
            Some(&self.root),
            &["symbolic-ref", "refs/remotes/origin/HEAD"],
        )?;
        if !ran.succeeded() {
            return Ok(None);
        }
        let Some(branch) = ran.stdout.trim().strip_prefix("refs/remotes/origin/") else {
            return Ok(None);
        };
        if branch.is_empty() {
            return Ok(None);
        }
        let target = format!("refs/remotes/origin/{branch}");
        let exists = spawn(
            Some(&self.root),
            &["rev-parse", "--verify", "--quiet", &target],
        )?;
        Ok(exists.succeeded().then(|| branch.to_owned()))
    }

    /// Fetches the base branch and pins the commit it points at. Called once
    /// per run: one base for every task, so a run's pull requests cannot
    /// disagree about where they started.
    ///
    /// The sha comes from `FETCH_HEAD` rather than `origin/<branch>`, because
    /// what a fetch maps into `refs/remotes/` depends on the clone's refspec —
    /// a `--single-branch` clone or a hand-edited remote would leave
    /// `origin/<branch>` stale or absent while `FETCH_HEAD` is by definition
    /// the tip just fetched.
    pub fn prepare_base(&self, base_branch: &str) -> Result<String, Error> {
        git(&self.root, &["fetch", "origin", base_branch])?;
        let sha = git(
            &self.root,
            &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
        )?;
        if !is_sha(&sha) {
            return Err(Error::Malformed(format!(
                "fetched {base_branch} and resolved \"{sha}\", which is not a commit"
            )));
        }
        Ok(sha)
    }
}

impl Repo {
    /// Guarantees the factory's own directory is ignored, repairing a missing
    /// entry instead of refusing to run. Called once per run, before the base
    /// is resolved.
    ///
    /// Whether a path is ignored is asked of git (`check-ignore`), not decided
    /// by matching text: a person who already wrote `.swfactory/` or relies on
    /// a global excludes file has said the same thing, and gets no redundant
    /// block appended.
    pub fn ensure_ignored(&self) -> Result<(), Error> {
        let tracked = git(&self.root, &["ls-files", "--", ".swfactory"])?;
        let offending: Vec<String> = tracked
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with(".swfactory/tasks/"))
            .map(str::to_owned)
            .collect();
        if !offending.is_empty() {
            return Err(Error::Tracked(offending));
        }

        for name in IGNORED_PATHS {
            let path = format!(".swfactory/{name}");
            let probe = spawn(Some(&self.root), &["check-ignore", "--quiet", &path])?;
            if !probe.succeeded() {
                return self.append_block();
            }
        }
        Ok(())
    }

    /// Appends the block, keeping everything already in the file byte for byte
    /// — no reordering, no deduplication, no reformatting, and the file's own
    /// line endings.
    fn append_block(&self) -> Result<(), Error> {
        let path = self.root.join(".gitignore");
        let existing = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(io(&path, error)),
        };
        let eol = if existing.ends_with(b"\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut text = String::from_utf8_lossy(&existing).into_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(eol);
        }
        for line in IGNORED_BLOCK {
            text.push_str(line);
            text.push_str(eol);
        }
        write_atomic(&path, text.as_bytes())
    }
}

impl Repo {
    /// Creates the attempt's worktree from the pinned base and returns it with
    /// the branch it owns.
    ///
    /// A worktree a killed run left behind is repaired rather than refused: the
    /// directory is one this module owns and deletes on every other exit path,
    /// so an unattended retry should not need a person at a terminal. Whatever
    /// edits were in it are discarded — a half-written tree is not an attempt.
    pub fn create(&self, task_id: &str, base_sha: &str) -> Result<Created, Error> {
        if !is_usable_id(task_id) {
            return Err(Error::BadId(task_id.to_owned()));
        }
        let branch = self.branch_for(task_id)?;
        let path = self.root.join(WORKTREES).join(task_id);
        let recovered = self.recover_stale(&path)?;
        let worktrees = self.root.join(WORKTREES);
        std::fs::create_dir_all(&worktrees).map_err(|error| io(&worktrees, error))?;

        let path_text = as_str(&path)?;
        let added = spawn(
            Some(&self.root),
            &[
                "worktree", "add", "--quiet", path_text, "-b", &branch, base_sha,
            ],
        )?;
        if !added.succeeded() {
            // No partial state: a directory or branch created before the
            // failure is gone before the error is returned.
            let _ = spawn(
                Some(&self.root),
                &["worktree", "remove", "--force", path_text],
            );
            if path.exists() {
                let _ = std::fs::remove_dir_all(&path);
            }
            let _ = spawn(
                Some(&self.root),
                &["branch", "--delete", "--force", &branch],
            );
            let _ = spawn(Some(&self.root), &["worktree", "prune"]);
            return Err(added.into_error());
        }
        Ok(Created {
            path,
            branch,
            recovered,
        })
    }

    /// Retires an attempt: the worktree always, the branch unless the caller
    /// says to keep it.
    ///
    /// The caller decides, because it is the only one that knows whether the
    /// branch was pushed and whether it is parking a `wip:` commit whose branch
    /// holds the only copy of the edits. Deleting a branch that is already gone,
    /// or a worktree that was never there, is success.
    pub fn remove(&self, worktree: &Path, branch: &str, keep_branch: bool) -> Result<(), Error> {
        if let Ok(text) = as_str(worktree) {
            let _ = spawn(Some(&self.root), &["worktree", "remove", "--force", text]);
        }
        if worktree.exists() {
            match std::fs::remove_dir_all(worktree) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io(worktree, error)),
            }
        }
        let _ = spawn(Some(&self.root), &["worktree", "prune"]);
        if !keep_branch {
            let _ = spawn(Some(&self.root), &["branch", "--delete", "--force", branch]);
        }
        Ok(())
    }

    /// Stages everything in the worktree and commits it. This is the only commit
    /// path in the codebase: a verified task's commit and the `wip:` commit that
    /// parks a failure differ only in who pushes them, so they cannot diverge.
    pub fn commit(&self, worktree: &Path, message: &str) -> Result<String, Error> {
        git(worktree, &["add", "--all"])?;
        git(worktree, &["commit", "--message", message])?;
        git(worktree, &["rev-parse", "HEAD"])
    }

    /// The change between the pinned base and the attempt's branch, as the
    /// report shows it: a stat line per file, then the patch cut at `max_lines`.
    ///
    /// Read from the branch rather than the worktree on purpose — a report is
    /// read after the worktree is gone, and the branch is what a person can
    /// still inspect.
    pub fn diff(&self, branch: &str, base_sha: &str, max_lines: usize) -> Result<Diff, Error> {
        let stat = git(&self.root, &["diff", "--stat", base_sha, branch, "--"])?;
        let patch = git(&self.root, &["diff", base_sha, branch, "--"])?;
        let lines = patch.lines().count();
        if max_lines == 0 || lines <= max_lines {
            return Ok(Diff {
                stat,
                patch,
                truncated: false,
            });
        }
        let cut: Vec<&str> = patch.lines().take(max_lines).collect();
        Ok(Diff {
            stat,
            patch: format!(
                "{}\n\ndiff truncated at {max_lines} of {lines} lines — git diff {base_sha}..{branch} shows the rest",
                cut.join("\n")
            ),
            truncated: true,
        })
    }

    /// Whether the agent changed anything. The run's only reason to fail a task
    /// before it reaches verification.
    pub fn has_changes(&self, worktree: &Path) -> Result<bool, Error> {
        let status = git(worktree, &["status", "--porcelain"])?;
        Ok(!status.is_empty())
    }

    /// Sends the branch to `origin` and sets it as its upstream. Never forced: a
    /// rejection is returned the way git said it.
    pub fn push(&self, branch: &str) -> Result<(), Error> {
        git(&self.root, &["push", "--set-upstream", "origin", branch])?;
        Ok(())
    }

    /// The branch this attempt owns: `factory/<task-id>`, then `-2`, `-3`, … for
    /// the first number neither a local nor a remote branch has taken. Branches
    /// are never reused, so a retry can never push onto an earlier attempt.
    fn branch_for(&self, task_id: &str) -> Result<String, Error> {
        let local = git(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/factory",
            ],
        )?;
        let local: Vec<&str> = local.lines().map(str::trim).collect();
        let remote = self.remote_branches()?;

        let mut attempt = 1;
        loop {
            let branch = if attempt == 1 {
                format!("factory/{task_id}")
            } else {
                format!("factory/{task_id}-{attempt}")
            };
            if !local.contains(&branch.as_str()) && !remote.iter().any(|name| name == &branch) {
                return Ok(branch);
            }
            attempt += 1;
        }
    }

    /// The remote's factory branches, listed once and then remembered. Asked of
    /// `ls-remote` rather than a fetch: what matters is which names are taken,
    /// not the objects behind them, and a fetch would write refs the run never
    /// reads.
    fn remote_branches(&self) -> Result<Vec<String>, Error> {
        let mut cache = self
            .remote_branches
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(branches) = cache.as_ref() {
            return Ok(branches.clone());
        }
        let listed = git(
            &self.root,
            &["ls-remote", "--heads", "origin", "refs/heads/factory/*"],
        )?;
        let branches: Vec<String> = listed
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(_, name)| name.trim().trim_start_matches("refs/heads/").to_owned())
            .collect();
        *cache = Some(branches.clone());
        Ok(branches)
    }

    /// Clears whatever a killed run left at this path, and says whether there
    /// was anything to clear.
    fn recover_stale(&self, path: &Path) -> Result<bool, Error> {
        let registered = self.registered_worktrees()?.iter().any(|tree| tree == path);
        let present = path.exists();
        if !registered && !present {
            return Ok(false);
        }
        if let Ok(text) = as_str(path) {
            let _ = spawn(Some(&self.root), &["worktree", "remove", "--force", text]);
        }
        if path.exists() {
            std::fs::remove_dir_all(path).map_err(|error| io(path, error))?;
        }
        let _ = spawn(Some(&self.root), &["worktree", "prune"]);
        Ok(true)
    }

    fn registered_worktrees(&self) -> Result<Vec<PathBuf>, Error> {
        let listed = git(&self.root, &["worktree", "list", "--porcelain"])?;
        Ok(listed
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(|path| PathBuf::from(path.trim()))
            .collect())
    }
}

/// What the module checks before an id becomes a path. The queue owns the full
/// rule, but this module builds a directory out of the same id, and a `..` here
/// would put a worktree outside `.swfactory/worktrees/`.
fn is_usable_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !id.contains("..")
}

fn as_str(path: &Path) -> Result<&str, Error> {
    path.to_str()
        .ok_or_else(|| Error::Malformed(format!("{} is not a UTF-8 path", path.display())))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let temp = path.with_extension("swfactory-tmp");
    std::fs::write(&temp, bytes).map_err(|error| io(&temp, error))?;
    std::fs::rename(&temp, path).map_err(|error| io(path, error))
}

fn is_sha(text: &str) -> bool {
    text.len() >= 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests;
