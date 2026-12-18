//! The subset of the `nix` crate that fish needs, for native Windows.
//!
//! Crates which use `nix::` contain `extern crate fish_winposix_nix as nix;` (Windows only).
#![cfg(windows)]
#![allow(non_camel_case_types, clippy::missing_safety_doc)]

pub use fish_winposix_libc as libc;
pub(crate) use fish_winposix_std as winstd;

pub mod errno;
pub mod fcntl;
pub mod sys;
pub mod unistd;

pub type Error = errno::Errno;
pub type Result<T, E = Error> = std::result::Result<T, E>;

use std::{
    ffi::{CStr, CString, OsStr},
    path::{Path, PathBuf},
};
use winstd::os::unix::ffi::OsStrExt as _;

/// This replaces fish's own `nix` module, whose name clashes with ours.
pub fn isatty(fd: i32) -> bool {
    unsafe { libc::isatty(fd) == 1 }
}

/// Something that can be converted to a C string.
pub trait NixPath {
    fn bytes(&self) -> &[u8];

    fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }
    fn len(&self) -> usize {
        self.bytes().len()
    }
    fn to_cstring(&self) -> Result<CString> {
        CString::new(self.bytes()).map_err(|_| Error::EINVAL)
    }
}

impl NixPath for CStr {
    fn bytes(&self) -> &[u8] {
        self.to_bytes()
    }
}
impl NixPath for OsStr {
    fn bytes(&self) -> &[u8] {
        self.as_bytes()
    }
}
impl NixPath for Path {
    fn bytes(&self) -> &[u8] {
        self.as_os_str().as_bytes()
    }
}
impl NixPath for PathBuf {
    fn bytes(&self) -> &[u8] {
        self.as_os_str().as_bytes()
    }
}
impl NixPath for str {
    fn bytes(&self) -> &[u8] {
        self.as_bytes()
    }
}
