//! Keeps the UCRT `errno` and the Win32 last-error in sync, because fish reads the former via
//! `Errno::last()` and the latter via `std::io::Error::last_os_error()`.
use crate::*;
use windows_sys::Win32::Foundation::*;

mod sys {
    unsafe extern "C" {
        pub fn _errno() -> *mut crate::c_int;
    }
}

pub fn get() -> c_int {
    unsafe { *sys::_errno() }
}

pub fn set(err: c_int) {
    unsafe {
        *sys::_errno() = err;
        SetLastError(to_win32(err));
    }
}

/// Set errno and return the usual POSIX failure value.
pub fn fail(err: c_int) -> c_int {
    set(err);
    -1
}

/// Like [`fail`], using the Win32 last-error.
pub fn fail_win32() -> c_int {
    fail(last_win32())
}

pub fn last_win32() -> c_int {
    from_win32(unsafe { GetLastError() })
}

pub fn from_win32(err: WIN32_ERROR) -> c_int {
    match err {
        ERROR_SUCCESS => 0,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_NAME | ERROR_BAD_PATHNAME
        | ERROR_INVALID_DRIVE | ERROR_BAD_NETPATH | ERROR_BAD_NET_NAME | ERROR_NOT_READY
        | ERROR_MOD_NOT_FOUND => ENOENT,
        ERROR_DIRECTORY => ENOTDIR,
        ERROR_ACCESS_DENIED
        | ERROR_SHARING_VIOLATION
        | ERROR_LOCK_VIOLATION
        | ERROR_WRITE_PROTECT
        | ERROR_PRIVILEGE_NOT_HELD
        | ERROR_ELEVATION_REQUIRED => EACCES,
        ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => EEXIST,
        ERROR_DIR_NOT_EMPTY => ENOTEMPTY,
        ERROR_INVALID_HANDLE => EBADF,
        ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED => EPIPE,
        ERROR_BAD_EXE_FORMAT | ERROR_EXE_MACHINE_TYPE_MISMATCH => ENOEXEC,
        ERROR_FILENAME_EXCED_RANGE => ENAMETOOLONG,
        ERROR_CANT_RESOLVE_FILENAME => ELOOP,
        ERROR_NOT_ENOUGH_MEMORY | ERROR_OUTOFMEMORY => ENOMEM,
        ERROR_TOO_MANY_OPEN_FILES => EMFILE,
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => ENOSPC,
        ERROR_NOT_SAME_DEVICE => EXDEV,
        ERROR_OPERATION_ABORTED | WSAEINTR_ => EINTR,
        WSAEWOULDBLOCK_ => EAGAIN,
        ERROR_INVALID_PARAMETER | ERROR_NOT_A_REPARSE_POINT | ERROR_NEGATIVE_SEEK => EINVAL,
        ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION => ENOTSUP,
        _ => EIO,
    }
}

/// A Win32 code for which `std::io::Error` reports the matching `ErrorKind`.
pub fn to_win32(err: c_int) -> WIN32_ERROR {
    match err {
        0 => ERROR_SUCCESS,
        ENOENT => ERROR_FILE_NOT_FOUND,
        ENOTDIR => ERROR_DIRECTORY,
        EACCES | EPERM => ERROR_ACCESS_DENIED,
        EEXIST => ERROR_ALREADY_EXISTS,
        ENOTEMPTY => ERROR_DIR_NOT_EMPTY,
        EBADF => ERROR_INVALID_HANDLE,
        EPIPE => ERROR_BROKEN_PIPE,
        ENOEXEC => ERROR_BAD_EXE_FORMAT,
        ENAMETOOLONG => ERROR_FILENAME_EXCED_RANGE,
        ELOOP => ERROR_CANT_RESOLVE_FILENAME,
        ENOMEM => ERROR_NOT_ENOUGH_MEMORY,
        EMFILE => ERROR_TOO_MANY_OPEN_FILES,
        ENOSPC => ERROR_DISK_FULL,
        EXDEV => ERROR_NOT_SAME_DEVICE,
        EINTR => WSAEINTR_,
        EAGAIN => WSAEWOULDBLOCK_,
        EINVAL => ERROR_INVALID_PARAMETER,
        ENOTSUP | ENOSYS => ERROR_NOT_SUPPORTED,
        _ => ERROR_GEN_FAILURE,
    }
}

const WSAEINTR_: WIN32_ERROR = 10004;
const WSAEWOULDBLOCK_: WIN32_ERROR = 10035;
