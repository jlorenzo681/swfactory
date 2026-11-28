//! Spec: src/config/SPEC.md — the one owner of `swfactory.toml`: reading it,
//! validating it, and rendering it for `init`.

use std::fmt;
use std::path::Path;

use toml_edit::{Document, Item, TableLike};

/// The file's name at the repository root. It is a constant, not a setting:
/// one file, one owner.
pub const FILE_NAME: &str = "swfactory.toml";

/// Every key path the file may hold. Used to walk it and to suggest a
/// spelling correction, so the two can never disagree.
const KNOWN_PATHS: [&str; 12] = [
    "base_branch",
    "concurrency",
    "plane",
    "plane.project",
    "plane.token_env",
    "plane.url",
    "plane.workspace",
    "verify",
    "verify_timeout_minutes",
    "worker",
    "worker.command",
    "worker.timeout_minutes",
];

/// The keys the optional `[plane]` table must hold once it exists. A repository
/// with no table has no Plane commands, which is not a problem to report.
const PLANE_KEYS: [&str; 4] = [
    "plane.project",
    "plane.token_env",
    "plane.url",
    "plane.workspace",
];

/// The required keys, in the order a missing one is reported.
const REQUIRED: [&str; 6] = [
    "base_branch",
    "concurrency",
    "verify",
    "verify_timeout_minutes",
    "worker.command",
    "worker.timeout_minutes",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub base_branch: String,
    pub concurrency: usize,
    pub verify: String,
    pub verify_timeout_minutes: u64,
    pub worker: Worker,
    /// Present only in a repository that mirrors a Plane project.
    pub plane: Option<Plane>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub command: String,
    pub timeout_minutes: u64,
}

/// Where the briefs come from. The token is not here: the table names the
/// environment variable it is read from, so the file stays committable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plane {
    pub url: String,
    pub workspace: String,
    pub project: String,
    pub token_env: String,
}

/// Every problem found in one reading of the file, in source order, with the
/// missing keys last. One run of one command should surface a whole hand-edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    messages: Vec<String>,
}

impl Error {
    fn one(message: String) -> Self {
        Self {
            messages: vec![message],
        }
    }

    pub fn messages(&self) -> &[String] {
        &self.messages
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.messages.join("\n"))
    }
}

impl std::error::Error for Error {}

/// Reads `<root>/swfactory.toml`. A missing file is its own message and its
/// own fix, so a first run in a fresh clone says what to do rather than
/// quoting an OS error.
pub fn load(root: &Path) -> Result<Config, Error> {
    let path = root.join(FILE_NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::one(format!("no {FILE_NAME} — run `swfactory init`")))
        }
        Err(error) => Err(Error::one(format!("{FILE_NAME}: {error}"))),
    }
}

/// Validates the file's text. `load()` is this plus reading the file; the
/// tests drive it directly with inline TOML.
pub fn parse(text: &str) -> Result<Config, Error> {
    let document: Document<String> = match text.parse() {
        Ok(document) => document,
        Err(error) => {
            let message: String = error
                .message()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let line = error
                .span()
                .map_or_else(|| String::from(FILE_NAME), |span| at_line(text, span.start));
            return Err(Error::one(format!("{line}: {message}")));
        }
    };

    let mut walk = Walk::new(text);
    walk.examine(document.as_table(), "");
    walk.finish()
}

/// The value `init` has for each key, or `None` when it could not detect one.
/// A `None` is rendered as a commented placeholder, which leaves the key
/// missing so the first run refuses with the line to fill in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InitValues {
    pub base_branch: Option<String>,
    pub concurrency: Option<usize>,
    pub verify: Option<String>,
    pub verify_timeout_minutes: Option<u64>,
    pub worker_command: Option<String>,
    pub worker_timeout_minutes: Option<u64>,
}

const PAD: usize = "verify_timeout_minutes".len();

/// Renders the file `init` writes. It is a pure function of the values it is
/// given: nothing is detected here, and no repository is inspected.
pub fn render(values: &InitValues) -> String {
    let mut out = String::from(
        "# swfactory.toml — written by `swfactory init`. A run is fully described\n\
         # by this file: no environment variables, no other config.\n\n",
    );

    push_top(
        &mut out,
        "base_branch",
        values.base_branch.as_deref().map(quote),
        "the branch pull requests target",
    );
    push_top(
        &mut out,
        "concurrency",
        values.concurrency.map(|n| n.to_string()),
        "how many tasks may run at once",
    );
    push_top(
        &mut out,
        "verify",
        values.verify.as_deref().map(quote),
        "the command that proves a task works",
    );
    push_top(
        &mut out,
        "verify_timeout_minutes",
        values.verify_timeout_minutes.map(|n| n.to_string()),
        "how long verification may take",
    );

    out.push('\n');
    match values.worker_command.as_deref() {
        Some(command) => {
            out.push_str("[worker]\n");
            out.push_str(&format!(
                "{:<PAD$} = {}\n",
                "command",
                quote(command),
                PAD = PAD
            ));
            push_inner(
                &mut out,
                "timeout_minutes",
                values.worker_timeout_minutes.map(|n| n.to_string()),
                "how long one agent run may take",
            );
        }
        None => {
            out.push_str(
                "# The agent command cannot be detected — it is whichever CLI you\n\
                 # already use. swfactory runs it in the task's worktree, and the\n\
                 # template must contain {prompt_file} or {worktree}.\n\
                 # [worker]\n\
                 # command         = \"claude -p {prompt_file}\"\n\
                 # timeout_minutes = 30\n",
            );
        }
    }

    // Never detected: a Plane project is a choice, and a run does not need one.
    // The block stays commented so the first `plane` command says what to fill
    // in, and a repository that does not use Plane is not handed a broken table.
    out.push_str(
        "\n# Optional: mirror a Plane project's Todo group into .swfactory/tasks/\n\
         # and send finished items back. Without this table the plane commands\n\
         # say so and exit 2. The token is read from the environment variable\n\
         # named here and never stored in this file.\n\
         # [plane]\n\
         # url       = \"https://api.plane.so\"\n\
         # workspace = \"my-workspace\"\n\
         # project   = \"PROJ\"\n\
         # token_env = \"PLANE_API_KEY\"\n",
    );
    out
}

fn push_top(out: &mut String, key: &str, value: Option<String>, hint: &str) {
    match value {
        Some(value) => out.push_str(&format!("{key:<PAD$} = {value}\n", PAD = PAD)),
        None => out.push_str(&format!(
            "# {key:<PAD$} = \"\"  # not detected — fill in {hint}\n",
            PAD = PAD
        )),
    }
}

fn push_inner(out: &mut String, key: &str, value: Option<String>, hint: &str) {
    match value {
        Some(value) => out.push_str(&format!("{key:<PAD$} = {value}\n", PAD = PAD)),
        None => out.push_str(&format!(
            "# {key:<PAD$} = \"\"  # not detected — fill in {hint}\n",
            PAD = PAD
        )),
    }
}

/// A TOML string literal. Commands carry quotes and backslashes often enough
/// that getting this wrong would render a file its own parser rejects.
fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            control if control < ' ' => out.push_str(&format!("\\u{:04X}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn at_line(text: &str, offset: usize) -> String {
    let line = text
        .get(..offset)
        .map_or(1, |head| 1 + head.matches('\n').count());
    format!("{FILE_NAME}: line {line}")
}

#[derive(Default)]
struct Raw {
    base_branch: Option<String>,
    concurrency: Option<usize>,
    verify: Option<String>,
    verify_timeout_minutes: Option<u64>,
    worker_command: Option<String>,
    worker_timeout_minutes: Option<u64>,
    plane_url: Option<String>,
    plane_workspace: Option<String>,
    plane_project: Option<String>,
    plane_token_env: Option<String>,
}

struct Walk<'a> {
    text: &'a str,
    messages: Vec<String>,
    seen: Vec<&'static str>,
    raw: Raw,
}

impl<'a> Walk<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            messages: Vec::new(),
            seen: Vec::new(),
            raw: Raw::default(),
        }
    }

    fn examine(&mut self, table: &dyn TableLike, prefix: &str) {
        for (name, _) in table.iter() {
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}.{name}")
            };
            let item = table.get(name).expect("iterating the table it came from");
            let key = table
                .get_key_value(name)
                .and_then(|(key, _)| key.span())
                .map(|span| at_line(self.text, span.start))
                .unwrap_or_else(|| FILE_NAME.to_owned());

            if let Some(known) = KNOWN_PATHS.iter().find(|known| **known == path) {
                self.seen.push(known);
            }

            match path.as_str() {
                "base_branch" => self.base_branch(item, &key),
                "concurrency" => self.concurrency(item, &key),
                "verify" => self.verify(item, &key),
                "verify_timeout_minutes" => {
                    self.raw.verify_timeout_minutes = self.minutes(&path, item, &key);
                }
                "worker" => match item.as_table_like() {
                    Some(inner) => self.examine(inner, "worker"),
                    None => {
                        // Its two keys are not missing, they are unreachable:
                        // reporting them as well would bury the real problem.
                        self.seen.push("worker.command");
                        self.seen.push("worker.timeout_minutes");
                        self.messages
                            .push(format!("{key}: worker must be a table, got {}", kind(item)));
                    }
                },
                "worker.command" => self.worker_command(item, &key),
                "worker.timeout_minutes" => {
                    self.raw.worker_timeout_minutes = self.minutes(&path, item, &key);
                }
                "plane" => match item.as_table_like() {
                    Some(inner) => self.examine(inner, "plane"),
                    None => {
                        // Same reasoning as `worker`: the four missing keys would
                        // bury the one real problem.
                        self.seen.extend(PLANE_KEYS);
                        self.messages
                            .push(format!("{key}: plane must be a table, got {}", kind(item)));
                    }
                },
                "plane.url" => {
                    self.raw.plane_url = self.plane_url(item, &key);
                }
                "plane.workspace" => {
                    self.raw.plane_workspace = self.slug("plane.workspace", item, &key);
                }
                "plane.project" => {
                    self.raw.plane_project = self.slug("plane.project", item, &key);
                }
                "plane.token_env" => {
                    self.raw.plane_token_env = self.token_env(item, &key);
                }
                unknown => self.unknown(unknown, &key),
            }
        }
    }

    fn finish(mut self) -> Result<Config, Error> {
        for path in REQUIRED {
            if !self.seen.contains(&path) {
                self.messages
                    .push(format!("{FILE_NAME}: missing required key \"{path}\""));
            }
        }

        // The Plane table is optional as a whole; its keys are not optional
        // within it. `plane` itself is only seen when the table is written.
        if self.seen.contains(&"plane") {
            for path in PLANE_KEYS {
                if !self.seen.contains(&path) {
                    self.messages
                        .push(format!("{FILE_NAME}: missing required key \"{path}\""));
                }
            }
        }

        if !self.messages.is_empty() {
            return Err(Error {
                messages: self.messages,
            });
        }

        let raw = self.raw;
        let plane = if self.seen.contains(&"plane") {
            Some(Plane {
                url: raw.plane_url.expect("checked present and valid"),
                workspace: raw.plane_workspace.expect("checked present and valid"),
                project: raw.plane_project.expect("checked present and valid"),
                token_env: raw.plane_token_env.expect("checked present and valid"),
            })
        } else {
            None
        };

        Ok(Config {
            base_branch: raw.base_branch.expect("checked present and valid"),
            concurrency: raw.concurrency.expect("checked present and valid"),
            verify: raw.verify.expect("checked present and valid"),
            verify_timeout_minutes: raw
                .verify_timeout_minutes
                .expect("checked present and valid"),
            worker: Worker {
                command: raw.worker_command.expect("checked present and valid"),
                timeout_minutes: raw
                    .worker_timeout_minutes
                    .expect("checked present and valid"),
            },
            plane,
        })
    }

    fn problem(&mut self, message: String) {
        self.messages.push(message);
    }

    fn string(&mut self, path: &str, item: &Item, key: &str) -> Option<String> {
        match item.as_str() {
            Some(value) => Some(value.to_owned()),
            None => {
                self.problem(format!(
                    "{key}: {path} must be a string, got {}",
                    kind(item)
                ));
                None
            }
        }
    }

    fn minutes(&mut self, path: &str, item: &Item, key: &str) -> Option<u64> {
        let Some(value) = item.as_integer() else {
            self.problem(format!(
                "{key}: {path} must be an integer, got {}",
                kind(item)
            ));
            return None;
        };
        if value < 1 {
            self.problem(format!("{key}: {path} must be at least 1, got {value}"));
            return None;
        }
        Some(value.cast_unsigned())
    }

    fn base_branch(&mut self, item: &Item, key: &str) {
        let Some(value) = self.string("base_branch", item, key) else {
            return;
        };
        if value.is_empty() {
            self.problem(format!("{key}: base_branch must not be empty"));
        } else if let Some(remote) = value.strip_prefix("origin/") {
            self.problem(format!(
                "{key}: base_branch must be a bare branch name, not \"{value}\" (the remote is always origin; use \"{remote}\")"
            ));
        } else if value.starts_with('-') {
            self.problem(format!(
                "{key}: base_branch must not start with '-', got \"{value}\""
            ));
        } else {
            self.raw.base_branch = Some(value);
        }
    }

    fn concurrency(&mut self, item: &Item, key: &str) {
        let Some(value) = item.as_integer() else {
            self.problem(format!(
                "{key}: concurrency must be an integer, got {}",
                kind(item)
            ));
            return;
        };
        if value < 1 {
            self.problem(format!(
                "{key}: concurrency must be at least 1, got {value}"
            ));
            return;
        }
        match usize::try_from(value) {
            Ok(value) => self.raw.concurrency = Some(value),
            Err(_) => self.problem(format!(
                "{key}: concurrency must fit this machine, got {value}"
            )),
        }
    }

    fn verify(&mut self, item: &Item, key: &str) {
        let Some(value) = self.string("verify", item, key) else {
            return;
        };
        if value.trim().is_empty() {
            self.problem(format!("{key}: verify must not be empty"));
        } else {
            self.raw.verify = Some(value);
        }
    }

    fn worker_command(&mut self, item: &Item, key: &str) {
        let Some(value) = self.string("worker.command", item, key) else {
            return;
        };
        if value.trim().is_empty() {
            self.problem(format!("{key}: worker.command must not be empty"));
        } else if !value.contains("{prompt_file}") && !value.contains("{worktree}") {
            self.problem(format!(
                "{key}: worker.command must contain {{prompt_file}} or {{worktree}}, or every task runs the same command"
            ));
        } else {
            self.raw.worker_command = Some(value);
        }
    }

    fn plane_url(&mut self, item: &Item, key: &str) -> Option<String> {
        let value = self.string("plane.url", item, key)?;
        if value.trim().is_empty() {
            self.problem(format!("{key}: plane.url must not be empty"));
        } else if value.contains(char::is_whitespace) {
            self.problem(format!(
                "{key}: plane.url must not contain whitespace, got \"{value}\""
            ));
        } else if !value.starts_with("http://") && !value.starts_with("https://") {
            self.problem(format!(
                "{key}: plane.url must start with http:// or https://, got \"{value}\""
            ));
        } else if let Some(bare) = value.strip_suffix('/') {
            // Paths are built by appending, so a trailing slash would double one.
            self.problem(format!(
                "{key}: plane.url must not end with '/', use \"{bare}\""
            ));
        } else {
            return Some(value);
        }
        None
    }

    /// A workspace slug or a project identifier: both are single path segments.
    fn slug(&mut self, path: &str, item: &Item, key: &str) -> Option<String> {
        let value = self.string(path, item, key)?;
        if value.trim().is_empty() {
            self.problem(format!("{key}: {path} must not be empty"));
        } else if value.contains('/') || value.contains(char::is_whitespace) {
            self.problem(format!(
                "{key}: {path} must be one slug with no '/' or space, got \"{value}\""
            ));
        } else {
            return Some(value);
        }
        None
    }

    fn token_env(&mut self, item: &Item, key: &str) -> Option<String> {
        let value = self.string("plane.token_env", item, key)?;
        let mut characters = value.chars();
        let first_is_letter = characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_');
        if !first_is_letter || !characters.all(|rest| rest.is_ascii_alphanumeric() || rest == '_') {
            self.problem(format!(
                "{key}: plane.token_env must be an environment variable name, got \"{value}\""
            ));
            return None;
        }
        Some(value)
    }

    fn unknown(&mut self, path: &str, key: &str) {
        let suggestion = suggest(path);
        let hint =
            suggestion.map_or_else(String::new, |name| format!(" (did you mean \"{name}\"?)"));
        self.problem(format!("{key}: unknown key \"{path}\"{hint}"));
    }
}

fn kind(item: &Item) -> &'static str {
    match item {
        Item::Table(_) => "table",
        Item::ArrayOfTables(_) => "array",
        Item::None => "nothing",
        Item::Value(value) => match value {
            toml_edit::Value::String(_) => "string",
            toml_edit::Value::Integer(_) => "integer",
            toml_edit::Value::Float(_) => "float",
            toml_edit::Value::Boolean(_) => "boolean",
            toml_edit::Value::Datetime(_) => "datetime",
            toml_edit::Value::Array(_) => "array",
            toml_edit::Value::InlineTable(_) => "table",
        },
    }
}

/// The closest known key path, when it is close enough to be an honest guess.
/// A wrong "did you mean" is worse than none, so the bar is one edit for a
/// short name and two for a long one. A bare leaf also matches a nested path's
/// leaf, which is how `command` written at the top level points at
/// `worker.command` instead of being reported as merely unknown.
fn suggest(unknown: &str) -> Option<&'static str> {
    let limit = if unknown.len() <= 6 { 1 } else { 2 };
    let mut best: Option<(usize, &'static str)> = None;
    for candidate in KNOWN_PATHS {
        let leaf = candidate.rsplit('.').next().unwrap_or(candidate);
        let distance = edit_distance(unknown, candidate).min(edit_distance(unknown, leaf));
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, candidate));
        }
    }
    best.filter(|(distance, _)| *distance <= limit)
        .map(|(_, candidate)| candidate)
}

fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];

    for (row, left_char) in left.iter().enumerate() {
        current[0] = row + 1;
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != right_char);
            current[column + 1] = substitution
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"
base_branch            = "main"
concurrency            = 2
verify                 = "bun test"
verify_timeout_minutes = 10

[worker]
command         = "claude -p {prompt_file}"
timeout_minutes = 30
"#;

    fn messages(text: &str) -> Vec<String> {
        parse(text)
            .expect_err("should be rejected")
            .messages()
            .to_vec()
    }

    fn assert_rejected(text: &str, expected: &str) {
        let found = messages(text);
        assert!(
            found.iter().any(|message| message.contains(expected)),
            "expected a message containing {expected:?}, got {found:#?}"
        );
    }

    #[test]
    fn a_complete_file_yields_every_value() {
        assert_eq!(
            parse(VALID).expect("valid"),
            Config {
                base_branch: "main".into(),
                concurrency: 2,
                verify: "bun test".into(),
                verify_timeout_minutes: 10,
                worker: Worker {
                    command: "claude -p {prompt_file}".into(),
                    timeout_minutes: 30,
                },
                plane: None,
            }
        );
    }

    #[test]
    fn an_inline_worker_table_is_the_same_table() {
        let text = VALID.replace(
            "[worker]\ncommand         = \"claude -p {prompt_file}\"\ntimeout_minutes = 30\n",
            "worker = { command = \"claude -p {worktree}\", timeout_minutes = 5 }\n",
        );
        let config = parse(&text).expect("valid");
        assert_eq!(config.worker.timeout_minutes, 5);
        assert_eq!(config.worker.command, "claude -p {worktree}");
    }

    #[test]
    fn every_rule_fails_with_its_own_message() {
        let cases = [
            ("base_branch = \"\"\n", "base_branch must not be empty"),
            (
                "base_branch = \"origin/main\"\n",
                "base_branch must be a bare branch name, not \"origin/main\"",
            ),
            (
                "base_branch = \"-rebase\"\n",
                "base_branch must not start with '-'",
            ),
            (
                "base_branch = 3\n",
                "base_branch must be a string, got integer",
            ),
            ("concurrency = 0\n", "concurrency must be at least 1, got 0"),
            (
                "concurrency = \"2\"\n",
                "concurrency must be an integer, got string",
            ),
            (
                "concurrency = 1.5\n",
                "concurrency must be an integer, got float",
            ),
            ("verify = \"   \"\n", "verify must not be empty"),
            ("verify = true\n", "verify must be a string, got boolean"),
            (
                "verify_timeout_minutes = 0\n",
                "verify_timeout_minutes must be at least 1, got 0",
            ),
            (
                "[worker]\ntimeout_minutes = 0\n",
                "worker.timeout_minutes must be at least 1, got 0",
            ),
            ("[worker]\ncmd = \"x\"\n", "unknown key \"worker.cmd\""),
            (
                "[worker]\ncommand = \"claude -p\"\n",
                "worker.command must contain {prompt_file} or {worktree}",
            ),
            ("worker = 3\n", "worker must be a table, got integer"),
            (
                "[worker]\ncommand = [1]\n",
                "worker.command must be a string, got array",
            ),
        ];
        for (fragment, expected) in cases {
            assert_rejected(fragment, expected);
        }
    }

    #[test]
    fn unknown_keys_are_errors_with_a_suggestion() {
        assert_rejected(
            "concurency = 2\n",
            r#"line 1: unknown key "concurency" (did you mean "concurrency"?)"#,
        );
        assert_rejected(
            "[workerr]\n",
            r#"unknown key "workerr" (did you mean "worker"?)"#,
        );
        // A known key in the wrong place is an unknown key where it stands.
        assert_rejected(
            "command = \"claude -p {worktree}\"\n",
            r#"(did you mean "worker.command"?)"#,
        );
        // Something unrelated gets no guess at all.
        let found = messages("colour = \"red\"\n");
        assert!(
            found
                .iter()
                .any(|message| message.contains(r#"unknown key "colour""#))
        );
        assert!(!found.iter().any(|message| message.contains("did you mean")));
    }

    #[test]
    fn each_required_key_has_a_suggestion_for_a_likely_typo() {
        let typos = [
            ("base_branch", "base_brunch"),
            ("concurrency", "concurrancy"),
            ("verify", "verfy"),
            ("verify_timeout_minutes", "verify_timeout_minute"),
            ("worker.command", "worker.comand"),
            ("worker.timeout_minutes", "worker.timeout_minute"),
        ];
        for (key, typo) in typos {
            let suggestion = suggest(typo).unwrap_or_else(|| panic!("no suggestion for {typo}"));
            assert_eq!(suggestion, key, "wrong suggestion for {typo}");
        }
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let found = messages(
            "concurency = \"two\"\nverify_timeout_minutes = 0\n\n[workerr]\ncommand = \"x\"\n",
        );
        // Three in source order, then the five the file never mentioned: it is
        // missing base_branch, concurrency, verify and both worker keys —
        // verify_timeout_minutes was present, so it is not one of them.
        assert_eq!(found.len(), 3 + 5, "{found:#?}");
        assert!(found[0].contains("unknown key \"concurency\""));
        assert!(found[1].contains("verify_timeout_minutes must be at least 1"));
        assert!(found[2].contains("unknown key \"workerr\""));
        for (message, path) in found[3..].iter().zip([
            "base_branch",
            "concurrency",
            "verify",
            "worker.command",
            "worker.timeout_minutes",
        ]) {
            assert!(
                message.contains(&format!("missing required key \"{path}\"")),
                "{message}"
            );
        }
    }

    #[test]
    fn an_empty_file_names_all_six_keys() {
        let found = messages("");
        assert_eq!(found.len(), REQUIRED.len(), "{found:#?}");
        for (message, path) in found.iter().zip(REQUIRED) {
            assert_eq!(
                message,
                &format!("swfactory.toml: missing required key \"{path}\"")
            );
        }
    }

    #[test]
    fn a_syntax_error_names_the_line_without_dumping_the_parser_error() {
        let found = messages("base_branch = \n");
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(
            found[0].starts_with("swfactory.toml: line 1: "),
            "{found:#?}"
        );
        assert!(
            !found[0].contains('\n'),
            "one message, one line: {found:#?}"
        );
    }

    #[test]
    fn line_numbers_point_at_the_offending_key() {
        assert_rejected(
            "base_branch = \"main\"\n\nconcurrency = 0\n",
            r#"swfactory.toml: line 3: concurrency must be at least 1"#,
        );
        assert_rejected(
            "base_branch = \"main\"\nconcurrency = 1\n\n[worker]\ncommand = \"none\"\n",
            r#"swfactory.toml: line 5: worker.command must contain"#,
        );
    }

    #[test]
    fn render_round_trips_through_parse() {
        let values = InitValues {
            base_branch: Some("trunk".into()),
            concurrency: Some(3),
            verify: Some("grep -q \"x\" . && echo 'ok'".into()),
            verify_timeout_minutes: Some(45),
            worker_command: Some("codex --prompt {prompt_file} \"quoted\" C:\\tmp".into()),
            worker_timeout_minutes: Some(90),
        };
        assert_eq!(
            parse(&render(&values)).expect("renders a loadable file"),
            Config {
                base_branch: "trunk".into(),
                concurrency: 3,
                verify: "grep -q \"x\" . && echo 'ok'".into(),
                verify_timeout_minutes: 45,
                worker: Worker {
                    command: "codex --prompt {prompt_file} \"quoted\" C:\\tmp".into(),
                    timeout_minutes: 90,
                },
                plane: None,
            }
        );
    }

    const PLANE: &str = r#"
[plane]
url       = "https://api.plane.so"
workspace = "acme"
project   = "PROJ"
token_env = "PLANE_API_KEY"
"#;

    #[test]
    fn a_plane_table_is_read_whole() {
        let config = parse(&format!("{VALID}{PLANE}")).expect("valid");
        assert_eq!(
            config.plane,
            Some(Plane {
                url: "https://api.plane.so".into(),
                workspace: "acme".into(),
                project: "PROJ".into(),
                token_env: "PLANE_API_KEY".into(),
            })
        );
    }

    #[test]
    fn no_plane_table_is_not_a_missing_key() {
        assert_eq!(parse(VALID).expect("valid").plane, None);
    }

    #[test]
    fn plane_keys_are_required_once_the_table_exists() {
        let text = format!("{VALID}\n[plane]\nurl = \"https://api.plane.so\"\n");
        let found = messages(&text);
        assert_eq!(
            found,
            [
                "swfactory.toml: missing required key \"plane.project\"",
                "swfactory.toml: missing required key \"plane.token_env\"",
                "swfactory.toml: missing required key \"plane.workspace\"",
            ]
        );
    }

    #[test]
    fn a_plane_string_is_one_problem_not_five() {
        // Written before the tables: a bare key after `[worker]` would belong to
        // it, and that is a different (also correct) complaint.
        let found = messages(&format!("plane = \"acme\"\n{VALID}"));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(found[0].contains("plane must be a table, got string"));
    }

    #[test]
    fn plane_values_are_checked_where_they_could_break_a_url_or_a_path() {
        // Rewrite one line of the table, keeping the other three valid.
        let line = |key: &str, value: &str| {
            let original = PLANE
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{key} ")))
                .expect("the key is in the table");
            format!("{VALID}{PLANE}").replace(original, &format!("{key} = \"{value}\""))
        };

        assert_rejected(
            &line("url", "api.plane.so"),
            "plane.url must start with http:// or https://",
        );
        assert_rejected(
            &line("url", "https://api.plane.so/"),
            "plane.url must not end with '/', use \"https://api.plane.so\"",
        );
        assert_rejected(
            &line("workspace", "acme/team"),
            "plane.workspace must be one slug",
        );
        assert_rejected(&line("project", ""), "plane.project must not be empty");
        assert_rejected(
            &line("token_env", "PLANE-API-KEY"),
            "plane.token_env must be an environment variable name",
        );
    }

    #[test]
    fn init_offers_a_commented_plane_block() {
        let rendered = render(&InitValues::default());
        assert!(rendered.contains("# [plane]"), "{rendered}");
        assert!(rendered.contains("# token_env"), "{rendered}");
    }

    #[test]
    fn a_placeholder_is_commented_out_so_the_first_run_names_what_to_fill_in() {
        let rendered = render(&InitValues::default());
        assert!(rendered.contains("# base_branch"), "{rendered}");
        assert!(rendered.contains("# [worker]"), "{rendered}");

        let found = messages(&rendered);
        assert_eq!(found.len(), REQUIRED.len(), "{found:#?}");
        for message in &found {
            assert!(message.contains("missing required key"), "{message}");
        }
    }

    #[test]
    fn load_reads_the_root_and_names_a_missing_file() {
        let root = std::env::temp_dir().join(format!("swfactory-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");

        let missing = load(&root).expect_err("no file yet");
        assert_eq!(
            missing.messages(),
            ["no swfactory.toml — run `swfactory init`"]
        );

        std::fs::write(root.join(FILE_NAME), VALID).expect("write");
        assert_eq!(load(&root).expect("valid").base_branch, "main");

        std::fs::remove_dir_all(&root).expect("clean up");
    }
}
