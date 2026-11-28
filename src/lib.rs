//! swfactory — a markdown task queue that turns each task into a git worktree,
//! an agent run, and a verified pull request. The architecture and every
//! module's contract live beside this code as `SPEC.md` files.

pub mod cli;
pub mod config;
pub mod exec;
pub mod plane;
pub mod queue;
pub mod verify;
pub mod worker;
pub mod worktree;
