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

/// One repository, opened once per run and shared by the task threads.
#[derive(Debug)]
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    pub fn new(root: impl Into<PathBuf>) -> Repo {
        Repo { root: root.into() }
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
