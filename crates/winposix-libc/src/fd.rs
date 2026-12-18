//! File descriptors are UCRT file descriptors. They are opened via Win32, because the UCRT cannot
//! open directories nor share files for deletion (which replacing files by renaming needs).
use crate::{console, errno, metadata, path, signals, *};
use std::{
    collections::HashMap,
    ffi::CStr,
    sync::{LazyLock, Mutex, Once, atomic::Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::OVERLAPPED, Pipes::PeekNamedPipe, Threading::*},
};

mod sys {
    use crate::{c_int, c_uint, c_void};
    pub type InvalidParameterHandler =
        extern "C" fn(*const u16, *const u16, *const u16, c_uint, usize);
    unsafe extern "C" {
        pub fn _get_osfhandle(fd: c_int) -> isize;
        pub fn _open_osfhandle(handle: isize, flags: c_int) -> c_int;
        pub fn _set_invalid_parameter_handler(
            handler: Option<InvalidParameterHandler>,
        ) -> Option<InvalidParameterHandler>;
        pub fn _read(fd: c_int, buf: *mut c_void, count: c_uint) -> c_int;
        pub fn _write(fd: c_int, buf: *const c_void, count: c_uint) -> c_int;
        pub fn _close(fd: c_int) -> c_int;
        pub fn _dup2(src: c_int, dst: c_int) -> c_int;
        pub fn _setmode(fd: c_int, mode: c_int) -> c_int;
    }
}

const O_BINARY: c_int = 0x8000;

/// What we need to know about an fd but the UCRT does not store.
#[derive(Default)]
pub(crate) struct FdInfo {
    nonblocking: bool,
    /// Whether this is the virtual directory "/".
    pub is_root: bool,
    /// Lock file which represents a flock() on this fd.
    lock: Option<usize>,
}

static FD_INFO: LazyLock<Mutex<HashMap<c_int, FdInfo>>> = LazyLock::new(Mutex::default);

pub(crate) fn with_info<R>(fd: c_int, func: impl FnOnce(&mut FdInfo) -> R) -> R {
    func(FD_INFO.lock().unwrap().entry(fd).or_default())
}

fn forget_info(fd: c_int) {
    if let Some(lock) = FD_INFO.lock().unwrap().remove(&fd).and_then(|i| i.lock) {
        unsafe { CloseHandle(lock as HANDLE) };
    }
}

/// Process-wide setup. Anything that fish does first ends up here.
pub fn init() {
    extern "C" fn ignore(_: *const u16, _: *const u16, _: *const u16, _: c_uint, _: usize) {}
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Make the UCRT return EBADF for bad fds, instead of terminating the process.
        unsafe { sys::_set_invalid_parameter_handler(Some(ignore)) };
        for fd in 0..=2 {
            unsafe { sys::_setmode(fd, O_BINARY) };
        }
        signals::init();
        console::init();
    });
}

/// The Win32 handle of an fd. On failure, errno is set to EBADF.
pub fn handle(fd: c_int) -> Option<HANDLE> {
    init();
    let h = unsafe { sys::_get_osfhandle(fd) };
    // -2 means that a standard stream is not connected to anything.
    if h == -1 || h == -2 {
        errno::set(EBADF);
        return None;
    }
    Some(h as HANDLE)
}

/// Give the handle to a new fd. The handle is closed on failure.
pub fn from_handle(h: HANDLE, flags: c_int) -> c_int {
    init();
    let fd = unsafe { sys::_open_osfhandle(h as isize, flags | O_BINARY | O_CLOEXEC) };
    if fd < 0 {
        unsafe { CloseHandle(h) };
        return errno::fail(EMFILE);
    }
    fd
}

pub fn duplicate_handle(h: HANDLE, inherit: bool) -> Option<HANDLE> {
    let mut res = std::ptr::null_mut();
    let me = unsafe { GetCurrentProcess() };
    let ok = unsafe {
        DuplicateHandle(
            me,
            h,
            me,
            &mut res,
            0,
            inherit.into(),
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        errno::fail_win32();
        return None;
    }
    Some(res)
}

pub unsafe fn open(path: *const c_char, flags: c_int) -> c_int {
    open_path(&path::cstr(unsafe { CStr::from_ptr(path) }), flags)
}

pub fn open_path(posix_path: &str, flags: c_int) -> c_int {
    let std_fd = match posix_path {
        "/dev/stdin" => Some(0),
        "/dev/stdout" => Some(1),
        "/dev/stderr" => Some(2),
        _ => posix_path
            .strip_prefix("/dev/fd/")
            .and_then(|fd| fd.parse().ok()),
    };
    if let Some(fd) = std_fd {
        return dup(fd);
    }
    let accmode = flags & O_ACCMODE;
    let native = match posix_path {
        "" => return errno::fail(ENOENT),
        "/dev/tty" if accmode == O_RDONLY => "CONIN$".to_owned(),
        "/dev/tty" => "CONOUT$".to_owned(),
        _ => path::to_native(posix_path),
    };
    let writable = match accmode {
        O_RDONLY => 0,
        // Not just FILE_APPEND_DATA, because MSYS programs can't write to such a handle.
        _ => GENERIC_WRITE,
    };
    let readable = if accmode == O_WRONLY { 0 } else { GENERIC_READ };
    let disposition = if flags & O_CREAT == 0 {
        OPEN_EXISTING
    } else if flags & O_EXCL != 0 {
        CREATE_NEW
    } else {
        OPEN_ALWAYS
    };
    let wide = path::native_to_wide(&native);
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            readable | writable,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            disposition,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    let is_dir = || {
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        attrs != INVALID_FILE_ATTRIBUTES && attrs & FILE_ATTRIBUTE_DIRECTORY != 0
    };
    if h == INVALID_HANDLE_VALUE {
        let err = errno::last_win32();
        return errno::fail(if err == EACCES && accmode != O_RDONLY && is_dir() {
            EISDIR
        } else {
            err
        });
    }
    let opened_dir = (flags & O_DIRECTORY != 0 || writable != 0) && is_dir();
    if flags & O_DIRECTORY != 0 && !opened_dir || writable != 0 && opened_dir {
        unsafe { CloseHandle(h) };
        return errno::fail(if opened_dir { EISDIR } else { ENOTDIR });
    }
    if flags & O_TRUNC != 0 && writable != 0 {
        // Not CREATE_ALWAYS, since that would reset the attributes.
        let info = FILE_END_OF_FILE_INFO { EndOfFile: 0 };
        unsafe {
            SetFileInformationByHandle(
                h,
                FileEndOfFileInfo,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        };
    }
    if flags & O_APPEND != 0 {
        unsafe { SetFilePointerEx(h, 0, std::ptr::null_mut(), FILE_END) };
    }
    // The UCRT moves to the end before each write.
    let fd = from_handle(h, flags & O_APPEND);
    if fd >= 0 {
        with_info(fd, |info| {
            *info = FdInfo {
                nonblocking: flags & O_NONBLOCK != 0,
                is_root: path::is_root(posix_path),
                lock: None,
            }
        });
    }
    fd
}

pub unsafe fn close(fd: c_int) -> c_int {
    init();
    forget_info(fd);
    let res = unsafe { sys::_close(fd) };
    // Pollers may be waiting for the other end of this pipe.
    wake_pollers();
    res
}

/// Duplicate to the lowest fd that is at least `min`.
fn dup_min(fd: c_int, min: c_int, cloexec: bool) -> c_int {
    let Some(h) = handle(fd) else { return -1 };
    let mut too_low = vec![];
    let res = loop {
        let Some(h) = duplicate_handle(h, !cloexec) else {
            break -1;
        };
        let new = from_handle(h, 0);
        if new < 0 || new >= min {
            break new;
        }
        too_low.push(new);
    };
    for fd in too_low {
        unsafe { sys::_close(fd) };
    }
    if res >= 0 {
        let is_root = with_info(fd, |info| info.is_root);
        with_info(res, |info| {
            *info = FdInfo {
                is_root,
                ..Default::default()
            }
        });
    }
    res
}

pub fn dup(fd: c_int) -> c_int {
    dup_min(fd, 0, false)
}

pub unsafe fn dup2(src: c_int, dst: c_int) -> c_int {
    if handle(src).is_none() {
        return -1;
    }
    if src == dst {
        return dst;
    }
    forget_info(dst);
    if unsafe { sys::_dup2(src, dst) } != 0 {
        return -1;
    }
    wake_pollers();
    dst
}

pub unsafe fn fcntl(fd: c_int, cmd: c_int, arg: c_int) -> c_int {
    let Some(h) = handle(fd) else { return -1 };
    match cmd {
        F_DUPFD => dup_min(fd, arg, false),
        F_DUPFD_CLOEXEC => dup_min(fd, arg, true),
        F_GETFD => {
            let mut flags = 0;
            if unsafe { GetHandleInformation(h, &mut flags) } == 0 {
                return errno::fail_win32();
            }
            if flags & HANDLE_FLAG_INHERIT == 0 {
                FD_CLOEXEC
            } else {
                0
            }
        }
        F_SETFD => {
            let inherit = if arg & FD_CLOEXEC == 0 {
                HANDLE_FLAG_INHERIT
            } else {
                0
            };
            if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, inherit) } == 0 {
                return errno::fail_win32();
            }
            0
        }
        F_GETFL => {
            if with_info(fd, |info| info.nonblocking) {
                O_NONBLOCK
            } else {
                0
            }
        }
        F_SETFL => {
            with_info(fd, |info| info.nonblocking = arg & O_NONBLOCK != 0);
            0
        }
        _ => errno::fail(EINVAL),
    }
}

pub unsafe fn isatty(fd: c_int) -> c_int {
    if handle(fd).is_some_and(console::is_console) {
        1
    } else {
        errno::set(ENOTTY);
        0
    }
}

/// Data that can be read without blocking. Err means that the write end was closed.
fn pipe_available(h: HANDLE) -> Result<u32, ()> {
    let mut avail = 0;
    let (buf, null) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { PeekNamedPipe(h, buf, 0, null, &mut avail, null) } != 0 {
        return Ok(avail);
    }
    match unsafe { GetLastError() } {
        ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => Err(()),
        _ => Ok(0),
    }
}

pub unsafe fn read(fd: c_int, buf: *mut c_void, count: size_t) -> ssize_t {
    let Some(h) = handle(fd) else { return -1 };
    let count = count.min(i32::MAX as usize) as c_uint;
    let nonblocking = with_info(fd, |info| info.nonblocking);
    if console::is_console(h) {
        let buf = unsafe { std::slice::from_raw_parts_mut(buf.cast(), count as usize) };
        return console::read(h, buf, nonblocking) as ssize_t;
    }
    if nonblocking && unsafe { GetFileType(h) } == FILE_TYPE_PIPE && pipe_available(h) == Ok(0) {
        return errno::fail(EAGAIN) as ssize_t;
    }
    unsafe { sys::_read(fd, buf, count) as ssize_t }
}

pub unsafe fn write(fd: c_int, buf: *const c_void, count: size_t) -> ssize_t {
    init();
    let res = unsafe { sys::_write(fd, buf, count.min(i32::MAX as usize) as c_uint) };
    if res < 0 {
        // Writing to a closed pipe is EINVAL or EPIPE, depending on how it was closed.
        if matches!(unsafe { GetLastError() }, ERROR_NO_DATA | ERROR_BROKEN_PIPE) {
            errno::set(EPIPE);
        }
    } else {
        wake_pollers();
    }
    res as ssize_t
}

pub unsafe fn access(path: *const c_char, mode: c_int) -> c_int {
    let path = path::cstr(unsafe { CStr::from_ptr(path) });
    let Ok(st) = metadata::stat_path(&path, true) else {
        return -1;
    };
    let needed = [(R_OK, 0o400), (W_OK, 0o200), (X_OK, 0o100)]
        .into_iter()
        .filter(|(flag, _)| mode & flag != 0)
        .fold(0, |acc, (_, bit)| acc | bit);
    if st.st_mode & needed != needed {
        return errno::fail(EACCES);
    }
    // The mode does not reflect ACLs, so try to open it for writing.
    let is_dir = st.st_mode & S_IFMT == S_IFDIR;
    if mode & (W_OK | R_OK) != 0 && st.st_mode & S_IFMT != S_IFCHR && !path::is_root(&path) {
        let wide = path::to_wide(&path);
        let wanted = match (mode & W_OK != 0, is_dir) {
            (true, true) => FILE_ADD_FILE,
            (true, false) => FILE_WRITE_DATA,
            (false, _) => FILE_READ_DATA,
        };
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                wanted,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(h) };
        } else if unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
            return errno::fail(EACCES);
        }
    }
    0
}

/// fish locks directories, which LockFileEx() does not support. Use a lock file in the temporary
/// directory which is named after the identity of the locked file.
pub unsafe fn flock(fd: c_int, op: c_int) -> c_int {
    if let Some(old) = with_info(fd, |info| info.lock.take()) {
        unsafe { CloseHandle(old as HANDLE) };
    }
    if op & LOCK_UN != 0 {
        return 0;
    }
    let Ok(st) = metadata::stat_fd(fd) else {
        return -1;
    };
    let dir = path::to_native("/tmp/fish-locks");
    unsafe { CreateDirectoryW(path::native_to_wide(&dir).as_ptr(), std::ptr::null()) };
    let wide = path::native_to_wide(&format!("{dir}\\{:x}-{:x}", st.st_dev, st.st_ino));
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return errno::fail_win32();
    }
    let mut flags = 0;
    if op & LOCK_EX != 0 {
        flags |= LOCKFILE_EXCLUSIVE_LOCK;
    }
    if op & LOCK_NB != 0 {
        flags |= LOCKFILE_FAIL_IMMEDIATELY;
    }
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    if unsafe { LockFileEx(h, flags, 0, 1, 0, &mut overlapped) } == 0 {
        let res = errno::fail_win32();
        unsafe { CloseHandle(h) };
        return res;
    }
    with_info(fd, |info| info.lock = Some(h as usize));
    0
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct pollfd {
    pub fd: c_int,
    pub events: c_short,
    pub revents: c_short,
}

pub unsafe fn poll(fds: *mut pollfd, nfds: nfds_t, timeout_ms: c_int) -> c_int {
    let fds = unsafe { std::slice::from_raw_parts_mut(fds, nfds as usize) };
    let timeout = (timeout_ms >= 0).then(|| Duration::from_millis(timeout_ms as u64));
    poll_impl(fds, timeout, true)
}

/// Events on which the current calls to poll() wait, in addition to their fds.
static POLLERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Make all calls to poll() look at their fds again. Anonymous pipes cannot be waited for, but
/// this covers all the pipes that are written to by this process.
pub fn wake_pollers() {
    for ev in POLLERS.lock().unwrap().iter() {
        unsafe { SetEvent(*ev as HANDLE) };
    }
}

struct Waker(HANDLE);

impl Waker {
    fn new() -> Self {
        let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        POLLERS.lock().unwrap().push(ev as usize);
        Self(ev)
    }
}

impl Drop for Waker {
    fn drop(&mut self) {
        POLLERS.lock().unwrap().retain(|ev| *ev != self.0 as usize);
        unsafe { CloseHandle(self.0) };
    }
}

/// poll() for reading. If `interruptible`, fail with EINTR if the main thread gets a signal.
pub fn poll_impl(fds: &mut [pollfd], timeout: Option<Duration>, interruptible: bool) -> c_int {
    init();
    let deadline = timeout.map(|t| Instant::now() + t);
    let signals_before = signals::DELIVERED.load(Ordering::SeqCst);
    let interruptible = interruptible && signals::is_main_thread();
    let waker = Waker::new();
    // Pipes which are written to by other processes need polling. Back off when nothing happens.
    let mut interval = Duration::from_micros(500);
    const MAX_INTERVAL: Duration = Duration::from_millis(15);
    loop {
        let mut ready = 0;
        let mut has_pipe = false;
        let mut console = None;
        for pfd in fds.iter_mut() {
            pfd.revents = match handle(pfd.fd) {
                None => POLLNVAL,
                Some(h) if console::is_console(h) => {
                    console = Some(h);
                    if console::is_readable(h) { POLLIN } else { 0 }
                }
                Some(h) if unsafe { GetFileType(h) } == FILE_TYPE_PIPE => {
                    has_pipe = true;
                    match pipe_available(h) {
                        Ok(0) => 0,
                        Ok(_) => POLLIN,
                        Err(()) => POLLHUP,
                    }
                }
                Some(_) => POLLIN,
            };
            ready += c_int::from(pfd.revents != 0);
        }
        if ready != 0 {
            return ready;
        }
        if interruptible && signals::DELIVERED.load(Ordering::SeqCst) != signals_before {
            return errno::fail(EINTR);
        }
        let mut wait = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if wait == Some(Duration::ZERO) {
            return 0;
        }
        if has_pipe {
            wait = Some(wait.map_or(interval, |w| w.min(interval)));
            interval = (interval * 2).min(MAX_INTERVAL);
        }
        let mut handles = vec![waker.0];
        handles.extend(console);
        wait_any(&handles, wait);
    }
}

/// Wait for any of the handles, with a better resolution than the default 15 milliseconds.
pub(crate) fn wait_any(handles: &[HANDLE], timeout: Option<Duration>) {
    thread_local!(static TIMER: HANDLE = unsafe {
        CreateWaitableTimerExW(
            std::ptr::null(),
            std::ptr::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS,
        )
    });
    let mut handles = handles.to_vec();
    if let Some(timeout) = timeout {
        let timer = TIMER.with(|t| *t);
        let due = -(timeout.as_nanos().div_ceil(100).min(i64::MAX as u128) as i64);
        unsafe { SetWaitableTimer(timer, &due, 0, None, std::ptr::null(), 0) };
        handles.push(timer);
    }
    unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
}
