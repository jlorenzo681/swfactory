//! Spec: src/queue/SPEC.md — the one reader and writer of task files.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The lock file inside `.swfactory/`. Its presence on disk means nothing;
/// only holding the advisory lock does.
pub const LOCK_FILE: &str = "lock";

/// Where a repository's task files live, relative to its root.
const TASKS_DIR: &str = "tasks";

/// The fields this module understands. Everything else in a task's
/// frontmatter is carried through untouched.
const KNOWN: [(&str, Field); 5] = [
    ("title", Field::Title),
    ("status", Field::Status),
    ("run", Field::Run),
    ("branch", Field::Branch),
    ("pr", Field::Pr),
];

/// The sections a task body must have, and the one it may have. Public because
/// a source adapter writes bodies too, and two spellings of `## Done when`
/// would drift apart the moment one of them changed.
pub const GOAL: &str = "## Goal";
pub const DONE_WHEN: &str = "## Done when";
pub const VERIFY: &str = "## Verify";

/// What the status field says. `Unknown` is a real value here rather than an
/// error: the record reports what the file says, and the refusal explains why
/// nothing will be claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Pending,
    Running,
    Done,
    Failed,
    Unknown(String),
}

impl Status {
    fn parse(value: &str) -> Self {
        match value {
            "pending" => Self::Pending,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            other => Self::Unknown(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Unknown(other) => other,
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a task will not be claimed. A refusal is never silently repaired into
/// `pending`: it is named, skipped for this run, and the run's exit code is
/// non-zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A status this version does not know — a typo, a status from a newer
    /// swfactory, or someone parking a task by hand.
    UnknownStatus(String),
    /// The task is missing sections an agent needs in order to work.
    MissingSections(Vec<&'static str>),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownStatus(value) => write!(
                f,
                "unknown status \"{value}\" (expected pending, running, done or failed)"
            ),
            Self::MissingSections(missing) => {
                write!(f, "missing {} section", missing.join(" and "))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Status,
    Run,
    Branch,
    Pr,
}

impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Status => "status",
            Self::Run => "run",
            Self::Branch => "branch",
            Self::Pr => "pr",
        }
    }

    const WRITE_ORDER: [Self; 5] = [Self::Title, Self::Status, Self::Run, Self::Branch, Self::Pr];
}

#[derive(Debug, Clone)]
enum Entry {
    /// A field this module owns, with the value as it stands on disk.
    Known(Field, Option<String>),
    /// A line this module does not understand, kept verbatim: a future field
    /// survives a run by an older swfactory.
    Unknown(String),
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: String,
    pub path: PathBuf,
    pub title: String,
    pub status: Status,
    pub run: Option<String>,
    pub branch: Option<String>,
    pub pr: Option<String>,
    pub body: String,
    pub goal: Option<String>,
    pub done_when: Option<String>,
    pub verify: Option<String>,
    pub refusals: Vec<Refusal>,
}

impl Task {
    pub fn is_valid(&self) -> bool {
        self.refusals.is_empty()
    }

    /// One line for the run's end-of-run warning, naming every reason at once.
    pub fn refusal_message(&self) -> String {
        self.refusals
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[derive(Debug)]
pub enum Error {
    /// Another run holds the advisory lock. Carries the pid recorded in the
    /// lock file when it can be read, so the message can name the process.
    AlreadyRunning(Option<u32>),
    UnknownTask(String),
    /// A task with this id is already in the queue. Creating is never an
    /// overwrite; that is what `replace` is for.
    Exists(String),
    /// The id would not survive being a file name and a branch suffix.
    BadId(String),
    /// The body would produce a refused task, so nothing was written.
    Refused {
        id: String,
        message: String,
    },
    WrongState {
        id: String,
        want: Status,
        got: Status,
    },
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning(Some(pid)) => {
                write!(f, "already running, pid {pid}")
            }
            Self::AlreadyRunning(None) => f.write_str("already running"),
            Self::UnknownTask(id) => write!(f, "no task \"{id}\""),
            Self::Exists(id) => write!(f, "task \"{id}\" already exists"),
            Self::BadId(id) => write!(
                f,
                "task id \"{id}\" may only contain letters, digits, '.', '_' and '-', and must not start with '.'"
            ),
            Self::Refused { id, message } => {
                write!(f, "task \"{id}\" cannot be created: {message}")
            }
            Self::WrongState { id, want, got } => {
                write!(f, "task \"{id}\" is {got}, expected {want}")
            }
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The running process's hold on `.swfactory/lock`. Dropping it releases the
/// lock; a crash releases it too, because the kernel does.
#[derive(Debug)]
pub struct Lock {
    /// Held only for its file descriptor: dropping it releases the lock, and so
    /// does the kernel when the process dies.
    _file: File,
}

/// Takes the repository's exclusive lock, or says who has it. The pid is read
/// only to be printed — liveness is the lock itself.
pub fn lock(root: &Path) -> Result<Lock, Error> {
    let dir = root.join(".swfactory");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(LOCK_FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;

    match file.try_lock() {
        Ok(()) => {
            let pid = std::process::id();
            let _ = std::fs::write(&path, format!("{pid}\n"));
            Ok(Lock { _file: file })
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let holder = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.trim().parse().ok());
            Err(Error::AlreadyRunning(holder))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(Error::Io(error)),
    }
}

/// Every task, parsed, in filename order. Read-only: `swfactory status` uses
/// this and must work while a run holds the lock.
pub fn list(root: &Path) -> Result<Vec<Task>, Error> {
    let dir = tasks_dir(root);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::Io(error)),
    };

    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        // Only `*.md`: a killed write leaves `*.md.tmp`, which must never be
        // mistaken for a task.
        if path.extension().is_some_and(|extension| extension == "md")
            && let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();

    ids.iter()
        .map(|id| read_task(&dir.join(format!("{id}.md"))))
        .collect()
}

fn tasks_dir(root: &Path) -> PathBuf {
    root.join(".swfactory").join(TASKS_DIR)
}

/// The writer half. Holding it means holding the lock, which is what makes
/// "a task can never start twice" true across two terminals; the mutex makes
/// it true for two slots inside one process.
pub struct Queue {
    root: PathBuf,
    guard: Mutex<()>,
    _lock: Lock,
}

impl Queue {
    pub fn open(root: &Path, lock: Lock) -> Self {
        Self {
            root: root.to_owned(),
            guard: Mutex::new(()),
            _lock: lock,
        }
    }

    pub fn list(&self) -> Result<Vec<Task>, Error> {
        list(&self.root)
    }

    fn tasks(&self) -> PathBuf {
        tasks_dir(&self.root)
    }

    /// Where a task's file would live, refusing an id that cannot be one: the id
    /// is a file name and a branch suffix at once, so a `/` in it would write
    /// outside the queue.
    fn path_for(&self, id: &str) -> Result<PathBuf, Error> {
        let usable = !id.is_empty()
            && !id.starts_with('.')
            && id
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character));
        if !usable {
            return Err(Error::BadId(id.to_owned()));
        }
        Ok(self.tasks().join(format!("{id}.md")))
    }

    /// Writes a new task, from a source adapter or from a person. It refuses an
    /// id that is already there, and it refuses a body that would come back as
    /// a refused task — in both cases writing nothing at all.
    pub fn create(&self, id: &str, title: &str, body: &str) -> Result<Task, Error> {
        let _guard = self.guard.lock().expect("queue mutex");
        let path = self.path_for(id)?;
        if path.is_file() {
            return Err(Error::Exists(id.to_owned()));
        }
        // A queue that has never held a task has no directory yet.
        std::fs::create_dir_all(self.tasks())?;
        let fresh = Task {
            id: id.to_owned(),
            path: path.clone(),
            title: title.to_owned(),
            status: Status::Pending,
            run: None,
            branch: None,
            pr: None,
            body: body.to_owned(),
            goal: None,
            done_when: None,
            verify: None,
            refusals: Vec::new(),
        };
        // An empty frontmatter block, so the fields written are the ones a
        // hand-written file gets: a title and a status.
        let text = Front {
            entries: Vec::new(),
            body: body.to_owned(),
        }
        .render(
            &fresh,
            &Changes {
                title: Some(title)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned),
                ..Changes::default()
            },
        );

        let task = parse_task(&path, &text);
        if !task.is_valid() {
            return Err(Error::Refused {
                id: id.to_owned(),
                message: task.refusal_message(),
            });
        }
        write_atomic(&path, &text)?;
        Ok(task)
    }

    /// Rewrites an existing task's title and body, keeping the state a run left
    /// on it: re-importing a finished task does not re-open it.
    pub fn replace(&self, id: &str, title: &str, body: &str) -> Result<Task, Error> {
        let _guard = self.guard.lock().expect("queue mutex");
        let task = self.task(id)?;
        let text = std::fs::read_to_string(&task.path)?;
        let front = Front::parse(&text);
        let updated = Front {
            entries: front.entries,
            body: body.to_owned(),
        }
        .render(
            &task,
            &Changes {
                title: Some(title)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned),
                ..Changes::default()
            },
        );

        let replaced = parse_task(&task.path, &updated);
        if !replaced.is_valid() {
            return Err(Error::Refused {
                id: id.to_owned(),
                message: replaced.refusal_message(),
            });
        }
        write_atomic(&task.path, &updated)?;
        Ok(replaced)
    }

    /// Finds the next `pending` task in filename order and marks it running,
    /// as one operation: a separate "find" and "claim" would be the race this
    /// exists to prevent.
    pub fn claim_next(&self) -> Result<Option<Task>, Error> {
        let _guard = self.guard.lock().expect("queue mutex");
        let token = claim_token(SystemTime::now(), std::process::id());

        for task in self.list()? {
            if task.status != Status::Pending || !task.is_valid() {
                continue;
            }
            let claimed = self.write(
                &task,
                &Changes {
                    status: Some(Status::Running),
                    run: Some(Some(token.clone())),
                    ..Changes::default()
                },
            )?;
            return Ok(Some(claimed));
        }
        Ok(None)
    }

    pub fn complete(&self, id: &str, branch: &str, pr: &str) -> Result<Task, Error> {
        self.transition(
            id,
            Status::Running,
            Status::Done,
            Changes {
                status: Some(Status::Done),
                run: Some(None),
                branch: Some(Some(branch.to_owned())),
                pr: Some(Some(pr.to_owned())),
                ..Changes::default()
            },
        )
    }

    /// Parks a failed attempt. `branch` is kept when the attempt left commits
    /// on it or pushed it, and dropped when it left nothing worth inspecting.
    pub fn fail(&self, id: &str, branch: Option<&str>) -> Result<Task, Error> {
        self.transition(
            id,
            Status::Running,
            Status::Failed,
            Changes {
                status: Some(Status::Failed),
                run: Some(None),
                // Named explicitly, so "no branch worth keeping" clears one the
                // file already had rather than quietly leaving it behind.
                branch: Some(branch.map(str::to_owned)),
                ..Changes::default()
            },
        )
    }

    /// Interrupted: back to `pending` with the claim cleared, so the next run
    /// picks it up as if it had never started.
    pub fn release(&self, id: &str) -> Result<Task, Error> {
        self.transition(
            id,
            Status::Running,
            Status::Pending,
            Changes {
                status: Some(Status::Pending),
                run: Some(None),
                ..Changes::default()
            },
        )
    }

    /// The only way out of `failed`, and only on request. The next attempt gets
    /// its own branch, so a stale `branch`/`pr` goes with the retry.
    pub fn retry(&self, id: &str) -> Result<Task, Error> {
        self.transition(
            id,
            Status::Failed,
            Status::Pending,
            Changes {
                status: Some(Status::Pending),
                run: Some(None),
                branch: Some(None),
                pr: Some(None),
                ..Changes::default()
            },
        )
    }

    /// Every task still marked `running` belonged to a run that is gone — this
    /// one holds the lock, so no other run can be alive. Called once at the
    /// start of a run; returns the ids it released.
    pub fn recover(&self) -> Result<Vec<String>, Error> {
        let _guard = self.guard.lock().expect("queue mutex");
        let mut released = Vec::new();
        for task in self.list()? {
            if task.status == Status::Running {
                self.write(
                    &task,
                    &Changes {
                        status: Some(Status::Pending),
                        run: Some(None),
                        ..Changes::default()
                    },
                )?;
                released.push(task.id);
            }
        }
        Ok(released)
    }

    fn transition(
        &self,
        id: &str,
        want: Status,
        to: Status,
        changes: Changes,
    ) -> Result<Task, Error> {
        let _guard = self.guard.lock().expect("queue mutex");
        let task = self.task(id)?;
        if task.status != want {
            return Err(Error::WrongState {
                id: id.to_owned(),
                want,
                got: task.status,
            });
        }
        debug_assert_eq!(changes.status, Some(to));
        self.write(&task, &changes)
    }

    fn task(&self, id: &str) -> Result<Task, Error> {
        let path = self.path_for(id)?;
        if !path.is_file() {
            return Err(Error::UnknownTask(id.to_owned()));
        }
        read_task(&path)
    }

    fn write(&self, task: &Task, changes: &Changes) -> Result<Task, Error> {
        let text = std::fs::read_to_string(&task.path)?;
        let front = Front::parse(&text);
        let updated = front.render(task, changes);
        write_atomic(&task.path, &updated)?;
        read_task(&task.path)
    }
}

/// Whether an id can be a file name and a branch suffix at once. Public because a
/// source adapter sends the same id back over a URL, and two rules for one
/// identifier would drift.
pub fn is_usable_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
}

/// The temp file cannot end in `.md`, so a crash between write and rename
/// leaves something `list()` will never mistake for a task.
fn write_atomic(path: &Path, text: &str) -> Result<(), Error> {
    let temp = path.with_extension("md.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

/// The fields one transition changes. `None` leaves a field alone; `Some(None)`
/// clears it.
#[derive(Debug, Default)]
struct Changes {
    title: Option<String>,
    status: Option<Status>,
    run: Option<Option<String>>,
    branch: Option<Option<String>>,
    pr: Option<Option<String>>,
}

fn claim_token(now: SystemTime, pid: u32) -> String {
    format!("{}/{}", iso8601_utc(now), pid)
}

fn iso8601_utc(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Howard Hinnant's days-to-civil conversion, so a claim token needs no date
/// library.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_position + 2) / 5 + 1) as u32;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// A task file split into the frontmatter lines it was written with and the
/// body that follows, which is never touched.
struct Front {
    entries: Vec<Entry>,
    body: String,
}

impl Front {
    fn parse(text: &str) -> Self {
        let mut lines = text.split_inclusive('\n');
        let Some(first) = lines.next() else {
            return Self {
                entries: Vec::new(),
                body: String::new(),
            };
        };
        if first.trim_end() != "---" {
            return Self {
                entries: Vec::new(),
                body: text.to_owned(),
            };
        }

        let mut entries = Vec::new();
        let mut consumed = first.len();
        let mut closed = false;
        for line in lines.by_ref() {
            consumed += line.len();
            if line.trim_end() == "---" {
                closed = true;
                break;
            }
            entries.push(parse_entry(line));
        }

        if !closed {
            // An unterminated block is not frontmatter: treat the whole file as
            // a body rather than rewriting a file we do not understand.
            return Self {
                entries: Vec::new(),
                body: text.to_owned(),
            };
        }

        Self {
            entries,
            body: text[consumed..].to_owned(),
        }
    }

    fn value(&self, field: Field) -> Option<&str> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Known(known, value) if *known == field => value.as_deref(),
            _ => None,
        })
    }

    /// Rebuilds the file: known fields at their original positions, unknown
    /// lines verbatim, then any known field that is newly set.
    fn render(&self, task: &Task, changes: &Changes) -> String {
        let mut entries = Vec::with_capacity(self.entries.len() + Field::WRITE_ORDER.len());
        let mut written: Vec<Field> = Vec::new();

        for entry in &self.entries {
            match entry {
                Entry::Unknown(line) => entries.push(line.clone()),
                Entry::Known(field, current) => {
                    if written.contains(field) {
                        continue;
                    }
                    let wanted = wanted(*field, task, changes, current.as_deref());
                    written.push(*field);
                    if let Some(value) = wanted {
                        entries.push(format!("{}: {value}", field.key()));
                    }
                }
            }
        }

        for field in Field::WRITE_ORDER {
            if written.contains(&field) {
                continue;
            }
            let current = self.value(field);
            if let Some(value) = wanted(field, task, changes, current) {
                entries.push(format!("{}: {value}", field.key()));
            }
        }

        let mut out = String::with_capacity(entries.len() * 24 + self.body.len() + 8);
        out.push_str("---\n");
        for entry in &entries {
            out.push_str(entry);
            out.push('\n');
        }
        out.push_str("---\n");

        if self.body.is_empty() {
            return out;
        }
        if !self.body.starts_with('\n') {
            // A bare file gains one blank line between the new block and the
            // body it already had; the body itself is untouched, and the next
            // rewrite finds the newline it just added.
            out.push('\n');
        }
        out.push_str(&self.body);
        out
    }
}

fn wanted(field: Field, task: &Task, changes: &Changes, current: Option<&str>) -> Option<String> {
    match field {
        Field::Title => changes.title.clone().or_else(|| current.map(str::to_owned)),
        Field::Status => Some(
            changes
                .status
                .clone()
                .unwrap_or_else(|| task.status.clone())
                .to_string(),
        ),
        Field::Run => changes
            .run
            .clone()
            .unwrap_or_else(|| current.map(str::to_owned)),
        Field::Branch => changes
            .branch
            .clone()
            .unwrap_or_else(|| current.map(str::to_owned)),
        Field::Pr => changes
            .pr
            .clone()
            .unwrap_or_else(|| current.map(str::to_owned)),
    }
}

fn parse_entry(line: &str) -> Entry {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    let Some((key, value)) = trimmed.split_once(':') else {
        return Entry::Unknown(trimmed.to_owned());
    };
    let key = key.trim();
    match KNOWN.iter().find(|(name, _)| *name == key) {
        Some((_, field)) => {
            let value = value.trim();
            Entry::Known(
                *field,
                Some(value)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
            )
        }
        None => Entry::Unknown(trimmed.to_owned()),
    }
}

fn read_task(path: &Path) -> Result<Task, Error> {
    let text = std::fs::read_to_string(path)?;
    Ok(parse_task(path, &text))
}

fn parse_task(path: &Path, text: &str) -> Task {
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_owned();
    let front = Front::parse(text);

    let status = Status::parse(front.value(Field::Status).unwrap_or("pending"));
    let body = front.body.clone();
    let sections = Sections::parse(&body);

    let title = front
        .value(Field::Title)
        .map(str::to_owned)
        .or_else(|| sections.title())
        .unwrap_or_else(|| id.clone());

    let mut refusals = Vec::new();
    if let Status::Unknown(raw) = &status {
        refusals.push(Refusal::UnknownStatus(raw.clone()));
    }
    let mut missing = Vec::new();
    if sections.section(GOAL).is_none() {
        missing.push(GOAL);
    }
    if sections.section(DONE_WHEN).is_none() {
        missing.push(DONE_WHEN);
    }
    if !missing.is_empty() {
        refusals.push(Refusal::MissingSections(missing));
    }

    Task {
        id,
        path: path.to_owned(),
        title,
        status,
        run: front.value(Field::Run).map(str::to_owned),
        branch: front.value(Field::Branch).map(str::to_owned),
        pr: front.value(Field::Pr).map(str::to_owned),
        goal: sections.section(GOAL),
        done_when: sections.section(DONE_WHEN),
        verify: sections.section(VERIFY).map(|text| strip_fences(&text)),
        body,
        refusals,
    }
}

/// The body's `#` and `##` headings and what sits under them. Deeper headings
/// (`###`) belong to the section they are written in, so a `### Notes` under
/// `## Goal` cannot truncate the goal an agent is given.
///
/// Public because a source adapter writes a body and has to know what the queue
/// will read out of it without keeping a second copy of the rule.
pub struct Sections {
    found: Vec<(String, String)>,
}

impl Sections {
    pub fn parse(body: &str) -> Self {
        let mut found: Vec<(String, String)> = Vec::new();
        let mut current: Option<(String, String)> = None;
        let mut fenced = false;

        for line in body.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                fenced = !fenced;
            }
            if !fenced && is_boundary(trimmed) {
                if let Some(section) = current.take() {
                    found.push(section);
                }
                current = Some((trimmed.trim_end().to_owned(), String::new()));
                continue;
            }
            if let Some((_, text)) = current.as_mut() {
                text.push_str(line);
                text.push('\n');
            }
        }
        if let Some(section) = current {
            found.push(section);
        }

        Self { found }
    }

    /// The section's text, trimmed; `None` when the body does not have it.
    pub fn section(&self, heading: &str) -> Option<String> {
        self.found
            .iter()
            .find(|(name, _)| name == heading)
            .map(|(_, text)| text.trim().to_owned())
    }

    /// The body's own `#` heading, which is the title when the frontmatter has
    /// none.
    fn title(&self) -> Option<String> {
        self.found.iter().find_map(|(name, _)| {
            let rest = name.strip_prefix("# ")?;
            let rest = rest.trim();
            (!rest.is_empty()).then(|| rest.to_owned())
        })
    }
}

/// A line that starts a new section: level one or two, because a `###` is a
/// detail inside one.
fn is_boundary(trimmed: &str) -> bool {
    trimmed.starts_with("# ") || trimmed.starts_with("## ") || trimmed.trim_end() == "##"
}

/// A `## Verify` section is a command. Fences are a common way to write one and
/// would otherwise be handed to `sh` as part of it.
fn strip_fences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests;
