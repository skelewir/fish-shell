//! The busybox applets, linked into fish. build.rs builds busybox-w32 with clang.

use crate::prelude::*;
use std::ffi::{CString, c_char, c_int};

unsafe extern "C" {
    fn find_applet_by_name(name: *const c_char) -> c_int;
    /// busybox's `main()`, renamed by build.rs.
    fn busybox_entry(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

/// Whether busybox has the applet `name`. busybox's `BB_OVERRIDE_APPLETS` variable can turn
/// off applets.
pub fn is_tool(name: &wstr) -> bool {
    let Ok(name) = CString::new(name.to_string()) else {
        return false;
    };
    unsafe { find_applet_by_name(name.as_ptr()) >= 0 }
}

/// Run an applet and return its exit status. The process stops after it, so the strings are not
/// freed (busybox can keep and change them).
pub fn run(name: &str, args: &[String]) -> i32 {
    let mut argv: Vec<*mut c_char> = std::iter::once(name)
        .chain(args.iter().map(String::as_str))
        .map(|arg| CString::new(arg).unwrap().into_raw())
        .collect();
    let argc = argv.len() as c_int;
    argv.push(std::ptr::null_mut());
    unsafe { busybox_entry(argc, argv.as_mut_ptr()) }
}
