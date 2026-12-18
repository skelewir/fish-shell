//! Unix tools in fish.exe, so that fish works on Windows without other tools. fish runs
//! `fish.exe` with the name of the tool as `argv[0]`.
//!
//! - By default, these are small versions of the tools that fish's own functions use (small.rs).
//!   fish uses them when PATH has no such command.
//! - With the `busybox` feature, they are the busybox applets (busybox.rs). fish uses them before
//!   the commands in PATH, except with `command`.

use crate::env::config_paths::{FishPath, get_fish_path};
use crate::prelude::*;

#[cfg(feature = "busybox")]
mod busybox;
#[cfg(feature = "busybox")]
pub use busybox::{is_tool, run};

#[cfg(not(feature = "busybox"))]
mod small;
#[cfg(not(feature = "busybox"))]
pub use small::{is_tool, run};

/// The path of fish.exe, which runs the tool `cmd`.
pub fn tool_path(cmd: &wstr) -> Option<WString> {
    if !is_tool(cmd) {
        return None;
    }
    match get_fish_path() {
        FishPath::Absolute(path) => {
            Some(path_from_native(&WString::from_str(&path.to_string_lossy())).into_owned())
        }
        FishPath::LookUpInPath => None,
    }
}

/// The path of fish.exe if the tool `cmd` comes before the commands in PATH.
pub fn tool_path_first(cmd: &wstr) -> Option<WString> {
    if cfg!(feature = "busybox") {
        tool_path(cmd)
    } else {
        None
    }
}

/// Whether a program found in PATH is a Windows program with the name of a tool (like
/// `sort`), which works differently.
pub fn is_windows_program(path: &wstr) -> bool {
    let Ok(root) = std::env::var("SystemRoot") else {
        return false;
    };
    let root = path_from_native(&WString::from_str(&root))
        .to_string()
        .to_lowercase()
        + "/";
    path.to_string().to_lowercase().starts_with(&root)
}
