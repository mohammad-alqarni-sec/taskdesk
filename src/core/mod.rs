//! Task domain: pure types and rules shared by the UI, CLI and MCP front ends.

pub mod bidi;
pub mod error;
pub mod links;
pub mod task;
pub mod time;

pub use error::{Error, Result};
pub use task::{Event, Link, LinkKind, NewTask, Patch, Priority, Status, Task};
