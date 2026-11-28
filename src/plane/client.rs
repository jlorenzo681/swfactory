//! One `curl` per request, and the token in a pipe rather than in `argv`.
//! Spec: src/plane/SPEC.md.

use std::io::Write;
use std::process::{Command, Stdio};

use super::Error;
use super::json::{self, Value};

pub struct Client {
    base: String,
    workspace: String,
    project: String,
    token: String,
}

impl Client {
    pub fn new(plane: &crate::config::Plane, token: String) -> Self {
        Self {
            // `config` already refuses a trailing `/`; trimming again keeps a
            // hand-built `Plane` in a test from producing `//api`.
            base: plane.url.trim_end_matches('/').to_owned(),
            workspace: plane.workspace.clone(),
            project: plane.project.clone(),
            token,
        }
    }

    /// A path under the configured project, e.g. `states/`.
    pub fn project_url(&self, tail: &str) -> String {
        format!(
            "{}/api/v2/workspaces/{}/projects/{}/{}",
            self.base, self.workspace, self.project, tail
        )
    }

    /// A path under the workspace, e.g. `work-items/PROJ-118/`.
    pub fn workspace_url(&self, tail: &str) -> String {
        format!(
            "{}/api/v2/workspaces/{}/{}",
            self.base, self.workspace, tail
        )
    }

    pub fn get(&self, url: &str) -> Result<Value, Error> {
        self.send("GET", url, None)
    }

    pub fn post(&self, url: &str, body: &str) -> Result<Value, Error> {
        self.send("POST", url, Some(body))
    }

    pub fn patch(&self, url: &str, body: &str) -> Result<Value, Error> {
        self.send("PATCH", url, Some(body))
    }

    fn send(&self, method: &str, url: &str, body: Option<&str>) -> Result<Value, Error> {
        let header = self.header()?;
        let mut command = Command::new("curl");
        command
            .arg("--silent")
            .arg("--show-error")
            // The token arrives on stdin, so `ps` never shows it.
            .arg("--config")
            .arg("-")
            .arg("--request")
            .arg(method)
            .arg("--connect-timeout")
            .arg("10")
            .arg("--max-time")
            .arg("60")
            // The status is what tells a refusal from a transport failure, so it
            // is read instead of `--fail`, which would throw the body away.
            .arg("--write-out")
            .arg("\\n%{http_code}")
            .arg(url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(body) = body {
            command
                .arg("--header")
                .arg("Content-Type: application/json");
            // The body is not a secret, and `{` first means curl cannot read it
            // as `@file`.
            command.arg("--data-binary").arg(body);
        }

        let mut child = command
            .spawn()
            .map_err(|error| Error::Curl(format!("could not run curl: {error}")))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        stdin
            .write_all(header.as_bytes())
            .map_err(|error| Error::Curl(format!("could not write to curl: {error}")))?;
        drop(stdin);

        let output = child
            .wait_with_output()
            .map_err(|error| Error::Curl(format!("curl did not finish: {error}")))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let (payload, status) = split_status(&stdout).ok_or_else(|| {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            Error::Curl(if stderr.is_empty() {
                "curl returned nothing".to_owned()
            } else {
                stderr
            })
        })?;

        if status >= 400 {
            return Err(Error::Http {
                status,
                message: complaint(&payload),
            });
        }
        // A 204 or an empty body is a success with nothing to read.
        if payload.trim().is_empty() {
            return Ok(Value::Null);
        }
        json::parse(&payload).map_err(Error::Json)
    }

    /// The `header` line for the config pipe. A token curl cannot quote verbatim
    /// is refused here rather than mangled into a header.
    pub fn header(&self) -> Result<String, Error> {
        if self.token.is_empty() {
            return Err(Error::TokenMissing(String::new()));
        }
        if self
            .token
            .chars()
            .any(|character| character.is_control() || "\"\\".contains(character))
        {
            return Err(Error::TokenUnquotable);
        }
        Ok(format!("header = \"X-Api-Key: {}\"\n", self.token))
    }
}

/// `--write-out` appends the status after a newline, so the last line is the
/// status and everything before it is the body.
fn split_status(stdout: &str) -> Option<(String, u16)> {
    let (payload, status) = stdout.rsplit_once('\n')?;
    Some((payload.to_owned(), status.trim().parse().ok()?))
}

/// Plane puts a readable reason in `error`, `detail` or `message`; anything else
/// is quoted as it arrived, truncated so one HTML error page cannot flood the
/// terminal.
fn complaint(payload: &str) -> String {
    if let Ok(value) = json::parse(payload) {
        for key in ["error", "detail", "message"] {
            if let Some(text) = value.get(key).and_then(Value::as_str) {
                return text.trim().to_owned();
            }
        }
    }
    let trimmed = payload.trim();
    let cut: String = trimmed.chars().take(200).collect();
    if trimmed.chars().count() > 200 {
        format!("{cut}…")
    } else if cut.is_empty() {
        "an empty response".to_owned()
    } else {
        cut
    }
}
