//! The standard library plus what it only has on Unix: `std::os::unix` and `std::os::fd`.
//!
//! Crates which need that contain `extern crate fish_winposix_std as std;` (Windows only). The
//! modules defined here shadow those of the real standard library. Files are UCRT file descriptors,
//! and paths are POSIX-style (see `fish_winposix_libc::path`).
#![cfg(windows)]

pub use std::*;

pub mod env;
pub mod fs;
pub mod os;
