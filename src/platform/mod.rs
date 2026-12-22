//! Thin wrappers over Win32. `unsafe` blocks live here and in `ui`; everything exported from
//! this module is safe to call unless marked otherwise.

pub mod desktop;
pub mod hotkey;
pub mod ipc;
pub mod shell;
pub mod test_mode;
pub mod win;
