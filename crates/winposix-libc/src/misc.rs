//! The rest.
use crate::{errno, path, *};
use std::sync::LazyLock;

mod sys {
    use crate::{c_char, c_int, size_t, time_t, tm};
    #[repr(C)]
    pub struct lconv {
        pub decimal_point: *mut c_char,
        pub thousands_sep: *mut c_char,
        pub grouping: *mut c_char,
        // The remaining fields are not needed.
    }
    unsafe extern "C" {
        pub fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
        pub fn _putenv_s(name: *const c_char, value: *const c_char) -> c_int;
        pub fn _localtime64_s(result: *mut tm, time: *const time_t) -> c_int;
        pub fn strftime(buf: *mut c_char, max: size_t, fmt: *const c_char, tm: *const tm)
        -> size_t;
        pub fn localeconv() -> *mut lconv;
    }
}
pub use sys::{lconv, localeconv, strftime};

/// There are no numeric user ids, so pretend to be an ordinary user unless we are elevated.
pub fn getuid() -> uid_t {
    static UID: LazyLock<uid_t> = LazyLock::new(|| {
        if unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0 {
            0
        } else {
            1000
        }
    });
    *UID
}

/// There is no user database to enumerate.
pub unsafe fn getpwent() -> *mut passwd {
    std::ptr::null_mut()
}
pub unsafe fn setpwent() {}
pub unsafe fn endpwent() {}

#[repr(C)]
pub struct passwd {
    pub pw_name: *mut c_char,
}

pub unsafe fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int {
    if overwrite == 0 && !unsafe { getenv(name) }.is_null() {
        return 0;
    }
    unsafe { sys::_putenv_s(name, value) }
}

pub unsafe fn unsetenv(name: *const c_char) -> c_int {
    unsafe { sys::_putenv_s(name, c"".as_ptr()) }
}

pub unsafe fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char {
    // The UCRT has no messages in other languages.
    if category == LC_MESSAGES {
        return c"C".as_ptr().cast_mut();
    }
    if locale.is_null() {
        return unsafe { sys::setlocale(category, locale) };
    }
    let mut name = unsafe { std::ffi::CStr::from_ptr(locale) }
        .to_bytes()
        .to_vec();
    // For "", POSIX uses the environment, but the UCRT uses the settings of the user.
    if name.is_empty() {
        let category_var = match category {
            LC_COLLATE => "LC_COLLATE",
            LC_CTYPE => "LC_CTYPE",
            LC_MONETARY => "LC_MONETARY",
            LC_NUMERIC => "LC_NUMERIC",
            LC_TIME => "LC_TIME",
            _ => "LC_ALL",
        };
        if let Some(value) = ["LC_ALL", category_var, "LANG"]
            .into_iter()
            .find_map(|var| std::env::var(var).ok().filter(|v| !v.is_empty()))
        {
            name = value.into_bytes();
        }
    }
    // The UCRT has no "C.UTF-8"; its "C" is the same except for the character set.
    if name.eq_ignore_ascii_case(b"C.UTF-8") || name.eq_ignore_ascii_case(b"C.utf8") {
        name = if category == LC_CTYPE {
            b".UTF-8".to_vec()
        } else {
            b"C".to_vec()
        };
    }
    // The UCRT wants "de-DE.UTF-8" for "de_DE.UTF-8".
    if let Some(pos) = name.iter().position(|&b| b == b'_') {
        name[pos] = b'-';
    }
    name.push(0);
    unsafe { sys::setlocale(category, name.as_ptr().cast()) }
}

pub unsafe fn localtime_r(time: *const time_t, result: *mut tm) -> *mut tm {
    if unsafe { sys::_localtime64_s(result, time) } == 0 {
        result
    } else {
        std::ptr::null_mut()
    }
}

#[repr(C)]
pub struct utsname {
    pub sysname: [c_char; 65],
    pub nodename: [c_char; 65],
    pub release: [c_char; 65],
    pub version: [c_char; 65],
    pub machine: [c_char; 65],
}

pub unsafe fn uname(buf: *mut utsname) -> c_int {
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    // Unlike GetVersionEx, this does not depend on the manifest of the program.
    unsafe { RtlGetVersion(&mut info) };
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    let set = |field: &mut [c_char; 65], value: &str| {
        let len = value.len().min(field.len() - 1);
        for (dst, src) in field.iter_mut().zip(&value.as_bytes()[..len]) {
            *dst = *src as c_char;
        }
        field[len] = 0;
    };
    let buf = unsafe { &mut *buf };
    set(&mut buf.sysname, "Windows_NT");
    set(&mut buf.nodename, &host);
    set(
        &mut buf.release,
        &format!("{}.{}", info.dwMajorVersion, info.dwMinorVersion),
    );
    set(&mut buf.version, &info.dwBuildNumber.to_string());
    set(&mut buf.machine, std::env::consts::ARCH);
    0
}

/// Only supports _CS_PATH.
pub unsafe fn confstr(_name: c_int, buf: *mut c_char, len: size_t) -> size_t {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let root = path::from_native(&root);
    let value = format!("{root}/System32:{root}\0");
    if !buf.is_null() && len >= value.len() {
        unsafe { buf.copy_from_nonoverlapping(value.as_ptr().cast(), value.len()) };
    }
    value.len()
}

pub unsafe fn sysconf(name: c_int) -> c_long {
    match name {
        _SC_ARG_MAX => 32767,
        _SC_CLK_TCK => 1000,
        _ => errno::fail(EINVAL) as c_long,
    }
}

pub unsafe fn pthread_atfork(
    _prepare: Option<unsafe extern "C" fn()>,
    _parent: Option<unsafe extern "C" fn()>,
    _child: Option<unsafe extern "C" fn()>,
) -> c_int {
    0
}

pub unsafe fn pthread_self() -> pthread_t {
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() as pthread_t }
}

#[derive(Clone, Copy, Debug)]
pub struct timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

impl timeval {
    fn from_100ns(time: u64) -> Self {
        Self {
            tv_sec: (time / 10_000_000) as i64,
            tv_usec: (time % 10_000_000 / 10) as i64,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct rusage {
    pub ru_utime: timeval,
    pub ru_stime: timeval,
    /// In KiB, like on Linux.
    pub ru_maxrss: i64,
}

pub fn rusage_self() -> rusage {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let me = unsafe { GetCurrentProcess() };
    let (user, system) = process::process_times(me).unwrap_or_default();
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    unsafe { K32GetProcessMemoryInfo(me, &mut counters, size_of_val(&counters) as u32) };
    rusage {
        ru_utime: timeval::from_100ns(user),
        ru_stime: timeval::from_100ns(system),
        ru_maxrss: (counters.PeakWorkingSetSize / 1024) as i64,
    }
}

pub fn rusage_children() -> rusage {
    let [user, system] = &process::CHILD_TIMES;
    rusage {
        ru_utime: timeval::from_100ns(user.load(std::sync::atomic::Ordering::Relaxed)),
        ru_stime: timeval::from_100ns(system.load(std::sync::atomic::Ordering::Relaxed)),
        ru_maxrss: 0,
    }
}

/// fish declares this function itself, so it needs to be a real symbol.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ctermid(buf: *mut c_char) -> *mut c_char {
    let name = c"/dev/tty";
    if buf.is_null() {
        return name.as_ptr().cast_mut();
    }
    unsafe { buf.copy_from_nonoverlapping(name.as_ptr(), name.count_bytes() + 1) };
    buf
}
