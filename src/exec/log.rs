//! One task's transcript: the log file on disk, and the last lines of this
//! invocation.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use super::{LOGS, Section, TAIL_LINES};

pub(super) struct Transcript {
    path: PathBuf,
    file: Option<File>,
    /// Set when the log cannot be written; reported to a person once, then
    /// forgotten. Streaming must never stall a command.
    failure: Option<String>,
    ring: VecDeque<String>,
}

impl Transcript {
    /// A first writer truncates the file; every later one appends after its own
    /// separator, so one task stays one file whatever ran.
    pub(super) fn open(root: &Path, task_id: &str, section: Section<'_>) -> Transcript {
        let path = root.join(LOGS).join(format!("{task_id}.log"));
        let later = match section {
            Section::First => None,
            Section::After(separator) => Some(separator),
        };
        let opened = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                let mut file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .append(later.is_some())
                    .truncate(later.is_none())
                    .open(&path)?;
                if let Some(separator) = later {
                    writeln!(file, "\n{separator}")?;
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
