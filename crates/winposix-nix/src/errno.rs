use fish_winposix_libc::{self as libc, errno};
use std::{ffi::CStr, fmt, io};

macro_rules! errnos {
    ($($name:ident)*) => {
        #[repr(i32)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Errno {
            UnknownErrno = 0,
            $($name = libc::$name,)*
        }
        impl Errno {
            pub const fn from_raw(err: i32) -> Self {
                match err {
                    $(libc::$name => Self::$name,)*
                    _ => Self::UnknownErrno,
                }
            }
        }
    };
}
errnos! {
    E2BIG EACCES EAGAIN EBADF EBUSY ECHILD EDOM EEXIST EFAULT EFBIG EINTR EINVAL EIO EISDIR ELOOP
    EMFILE ENAMETOOLONG ENFILE ENODEV ENOENT ENOEXEC ENOMEM ENOSPC ENOSYS ENOTDIR ENOTEMPTY ENOTTY
    ENXIO EPERM EPIPE ERANGE EROFS ESPIPE ESRCH ETXTBSY EXDEV
}

impl Errno {
    pub const EWOULDBLOCK: Errno = Errno::EAGAIN;

    pub fn last() -> Self {
        Self::from_raw(errno::get())
    }
    pub fn last_raw() -> i32 {
        errno::get()
    }
    pub fn set(self) {
        errno::set(self as i32);
    }
    pub fn set_raw(err: i32) {
        errno::set(err);
    }
    pub fn desc(self) -> &'static str {
        if self == Self::ELOOP {
            return "Too many levels of symbolic links";
        }
        // Apart from unknown values, the UCRT returns string literals, all of them ASCII.
        // It copies them to a buffer, however.
        let msg = unsafe { CStr::from_ptr(libc::strerror(self as i32)) };
        let msg = msg.to_string_lossy().into_owned();
        static MESSAGES: std::sync::Mutex<Vec<(i32, &'static str)>> =
            std::sync::Mutex::new(Vec::new());
        let mut messages = MESSAGES.lock().unwrap();
        if let Some((_, msg)) = messages.iter().find(|(err, _)| *err == self as i32) {
            return msg;
        }
        let msg: &'static str = Box::leak(msg.into_boxed_str());
        messages.push((self as i32, msg));
        msg
    }
    /// Convert the usual return value of a libc function.
    pub(crate) fn result(res: i32) -> crate::Result<i32> {
        if res == -1 {
            Err(Self::last())
        } else {
            Ok(res)
        }
    }
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}: {}", self.desc())
    }
}

impl std::error::Error for Errno {}

impl From<Errno> for io::Error {
    fn from(err: Errno) -> Self {
        Self::from_raw_os_error(errno::to_win32(err as i32) as i32)
    }
}

impl TryFrom<io::Error> for Errno {
    type Error = io::Error;
    fn try_from(err: io::Error) -> Result<Self, io::Error> {
        match err.raw_os_error() {
            Some(code) => Ok(Self::from_raw(errno::from_win32(code as u32))),
            None => Err(err),
        }
    }
}
