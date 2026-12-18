//! The subset of POSIX `libc` that fish needs, for native Windows.
//!
//! Crates which use `libc::` contain `extern crate fish_winposix_libc as libc;` (Windows only), so
//! their code does not need to know about Windows. Everything the Universal CRT already offers with
//! POSIX semantics is used from there; Win32 is used for the rest (consoles, processes, signals,
//! directory handles).
//!
//! Paths are POSIX-style on the fish side (`/c/Users/me`) and are translated here, see [`path`].
#![cfg(windows)]
// A HANDLE is a pointer type, but it is never dereferenced.
#![allow(clippy::not_unsafe_ptr_arg_deref)]
// As in the C library, the error is in errno.
#![allow(clippy::result_unit_err)]
#![allow(non_camel_case_types, non_snake_case, clippy::missing_safety_doc)]

// What the real libc crate has for the UCRT and which is fine as it is.
pub use ::libc::{
    E2BIG, EACCES, EAGAIN, EBADF, EBUSY, ECHILD, EDEADLK, EDOM, EEXIST, EFAULT, EFBIG, EINTR,
    EINVAL, EIO, EISDIR, EMFILE, EMLINK, ENAMETOOLONG, ENFILE, ENODEV, ENOENT, ENOEXEC, ENOLCK,
    ENOMEM, ENOSPC, ENOSYS, ENOTDIR, ENOTEMPTY, ENOTTY, ENXIO, EPERM, EPIPE, ERANGE, EROFS, ESPIPE,
    ESRCH, ETXTBSY, EXDEV, EXIT_FAILURE, EXIT_SUCCESS, LC_COLLATE, LC_CTYPE, LC_MONETARY,
    LC_NUMERIC, LC_TIME, atexit, c_char, c_int, c_long, c_short, c_uint, c_ushort, c_void, getenv,
    sighandler_t, size_t, sscanf, ssize_t, strerror, system, time_t, tm,
};

pub mod console;
mod consts;
pub mod dir;
pub mod errno;
pub mod fd;
pub mod metadata;
pub mod misc;
pub mod path;
pub mod process;
pub mod signals;

// These shadow the definitions of the real libc crate.
pub use console::{ioctl, tcgetattr, tcsetattr, termios, winsize};
pub use consts::*;
pub use dir::{DIR, closedir, dirent, dirfd, opendir, readdir, rewinddir};
pub use fd::{access, close, dup, dup2, fcntl, flock, isatty, open, poll, pollfd, read, write};
pub use metadata::{chmod, stat};
pub use misc::*;
pub use process::{
    _exit, execve, fork, getpgid, getpgrp, getpid, kill, posix_spawn,
    posix_spawn_file_actions_addclose, posix_spawn_file_actions_adddup2,
    posix_spawn_file_actions_destroy, posix_spawn_file_actions_init, posix_spawn_file_actions_t,
    posix_spawnattr_destroy, posix_spawnattr_init, posix_spawnattr_setflags,
    posix_spawnattr_setpgroup, posix_spawnattr_setsigdefault, posix_spawnattr_setsigmask,
    posix_spawnattr_t, setpgid, tcgetpgrp, tcsetpgrp, waitpid,
};
pub use signals::{
    pthread_kill, raise, sigaction, sigaddset, sigemptyset, siginfo_t, signal, sigprocmask,
    sigset_t,
};
