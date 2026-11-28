//! What the agent is told, and what the fix turn adds to it.
//!
//! The wording lives here rather than in the run loop because it is part of the
//! agent contract: every agent gets the same five statements, and the fix turn
//! cannot drift from the first turn.

use std::path::PathBuf;

use super::{Error, Fix, Request, TAIL_LINES, prompt_path, tail_lines};

/// Renders the prompt and writes it to [`prompt_path`](super::prompt_path),
/// creating `.swfactory/prompts/` if this is the run's first prompt.
pub fn write(request: &Request) -> Result<PathBuf, Error> {
    let path = prompt_path(request.root, request.task_id);
    let body = text(request);
    let written = || {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(&path, body)
    };
    written().map_err(|error| Error::Prompt {
        path: path.clone(),
        error,
    })?;
    Ok(path)
}

/// The prompt's text, without touching the disk.
pub fn text(request: &Request) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!("# {}\n\n", request.title));
    prompt.push_str(&format!(
        "You are in a git worktree at `{}` on branch `{}`. Make the change there.\n\n",
        request.worktree.display(),
        request.branch
    ));
    prompt.push_str(&format!("{}\n\n", request.body.trim_end()));
    prompt.push_str(&format!(
        "## Verify\n\nRun this command and make it pass:\n\n```\n{}\n```\n\n",
        request.verify
    ));
    prompt.push_str(
        "Do not commit, do not push, and do not open a pull request — swfactory does that \
         after it has read the worktree.\n\
         The diff on this branch is the deliverable: an answer in chat is not the job.\n",
    );
    if let Some(fix) = request.fix {
        prompt.push_str(&fix_section(fix));
    }
    prompt
}

fn fix_section(fix: &Fix) -> String {
    let tail = tail_lines(fix.tail.trim_end(), TAIL_LINES);
    let mut section = format!(
        "\n## The previous attempt\n\n`{}` {}.\n",
        fix.command,
        fix.failure.sentence()
    );
    if !tail.is_empty() {
        section.push_str(&format!(
            "\nThe last lines of its output:\n\n```\n{tail}\n```\n"
        ));
    }
    section.push_str(
        "\nThe work so far is in this worktree — continue from it rather than starting over, \
         and make the command above pass.\n",
    );
    section
}
