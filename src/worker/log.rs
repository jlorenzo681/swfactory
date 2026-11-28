//! One task's transcript: the log file on disk, and the last lines of this turn.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use super::{TAIL_LINES, log_path};

/// The separator a later turn appends under, so one task stays one file.
const SEPARATOR: &str = "--- fix turn ---";

pub(super) struct Transcript {
    path: PathBuf,
    file: Option<File>,
    /// Set when the log cannot be written; reported to a person once, then
    /// forgotten. Streaming must never stall a task.
    failure: Option<String>,
    ring: VecDeque<String>,
}

impl Transcript {
    /// The first turn truncates the file; every later one appends after the
    /// separator.
    pub(super) fn open(root: &Path, task_id: &str, later_turn: bool) -> Transcript {
        let path = log_path(root, task_id);
        let opened = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                let mut file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .append(later_turn)
                    .truncate(!later_turn)
                    .open(&path)?;
                if later_turn {
                    writeln!(file, "\n{SEPARATOR}")?;
                }
                Ok(file)
            });
        let mut transcript = Transcript {
            path,
            file: None,
            failure: None,
            ring: VecDeque::new(),
        };
        match opened {
            Ok(file) => transcript.file = Some(file),
            Err(error) => transcript.failure = Some(transcript.cannot_write(&error)),
        }
        transcript
    }

    /// Records one line: into the ring that feeds the tail, then to disk.
    /// Returns the one warning a log is allowed to produce.
    pub(super) fn push(&mut self, line: &str) -> Option<String> {
        if self.ring.len() == TAIL_LINES {
            self.ring.pop_front();
        }
        self.ring.push_back(line.to_owned());
        if let Some(message) = self.failure.take() {
            return Some(message);
        }
        let file = self.file.as_mut()?;
        match writeln!(file, "{line}") {
            Ok(()) => None,
            Err(error) => {
                self.file = None;
                Some(self.cannot_write(&error))
            }
        }
    }

    pub(super) fn tail(&self) -> String {
        self.ring
            .iter()
            .cloned()
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn cannot_write(&self, error: &std::io::Error) -> String {
        format!("could not write {}: {error}", self.path.display())
    }
}
