use crate::{
    NixPath, Result,
    errno::Errno,
    fcntl::OFlag,
    sys::stat::Mode,
    winstd::os::fd::{AsFd, AsRawFd as _, FromRawFd as _, OwnedFd},
};
use fish_winposix_libc::{self as libc, dir, path};
use std::{ffi::OsString, fmt, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pid(i32);

impl Pid {
    pub const fn from_raw(pid: i32) -> Self {
        Self(pid)
    }
    pub const fn as_raw(self) -> i32 {
        self.0
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub fn getpid() -> Pid {
    Pid(unsafe { libc::getpid() })
}
pub fn getpgrp() -> Pid {
    Pid(unsafe { libc::getpgrp() })
}
pub fn setpgid(pid: Pid, pgid: Pid) -> Result<()> {
    Errno::result(unsafe { libc::setpgid(pid.0, pgid.0) }).map(drop)
}
pub fn tcgetpgrp(fd: impl AsFd) -> Result<Pid> {
    Errno::result(unsafe { libc::tcgetpgrp(fd.as_fd().as_raw_fd()) }).map(Pid)
}
pub fn tcsetpgrp(fd: impl AsFd, pgid: Pid) -> Result<()> {
    Errno::result(unsafe { libc::tcsetpgrp(fd.as_fd().as_raw_fd(), pgid.0) }).map(drop)
}

macro_rules! ids {
    ($($name:ident)*) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
            pub struct $name(u32);
            impl $name {
                pub const fn from_raw(id: u32) -> Self {
                    Self(id)
                }
                pub const fn as_raw(self) -> u32 {
                    self.0
                }
                pub fn current() -> Self {
                    Self(libc::getuid())
                }
                pub fn effective() -> Self {
                    Self::current()
                }
            }
        )*
    };
}
ids!(Uid Gid);

pub fn getuid() -> Uid {
    Uid::current()
}
pub fn geteuid() -> Uid {
    Uid::current()
}
pub fn getegid() -> Gid {
    Gid::current()
}

impl Uid {
    pub fn is_root(self) -> bool {
        self.0 == 0
    }
}

/// Only the current user is known.
#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub uid: Uid,
    pub gid: Gid,
    pub dir: PathBuf,
}

impl User {
    fn current() -> Option<Self> {
        Some(Self {
            name: std::env::var("USERNAME").ok()?,
            uid: Uid::current(),
            gid: Gid::current(),
            dir: path::from_native(&std::env::var("USERPROFILE").ok()?).into(),
        })
    }
    pub fn from_name(name: &str) -> Result<Option<Self>> {
        Ok(Self::current().filter(|user| user.name.eq_ignore_ascii_case(name)))
    }
    pub fn from_uid(uid: Uid) -> Result<Option<Self>> {
        Ok(Self::current().filter(|user| user.uid == uid))
    }
}

pub fn gethostname() -> Result<OsString> {
    std::env::var_os("COMPUTERNAME").ok_or(Errno::ENOENT)
}

/// Only used to recognize Unix virtual consoles.
pub fn ttyname(_fd: impl AsFd) -> Result<PathBuf> {
    Err(Errno::ENOTTY)
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct AccessFlags: i32 {
        const F_OK = libc::F_OK;
        const R_OK = libc::R_OK;
        const W_OK = libc::W_OK;
        const X_OK = libc::X_OK;
    }
}

pub fn access<P: NixPath + ?Sized>(path: &P, mode: AccessFlags) -> Result<()> {
    let path = path.to_cstring()?;
    Errno::result(unsafe { libc::access(path.as_ptr(), mode.bits()) }).map(drop)
}

pub fn read(fd: impl AsFd, buf: &mut [u8]) -> Result<usize> {
    let fd = fd.as_fd().as_raw_fd();
    let res = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    Errno::result(res as i32).map(|len| len as usize)
}

pub fn write(fd: impl AsFd, buf: &[u8]) -> Result<usize> {
    let fd = fd.as_fd().as_raw_fd();
    let res = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
    Errno::result(res as i32).map(|len| len as usize)
}

mod sys {
    unsafe extern "C" {
        pub fn _pipe(fds: *mut i32, size: u32, mode: i32) -> i32;
        pub fn _commit(fd: i32) -> i32;
        pub fn _lseeki64(fd: i32, offset: i64, whence: i32) -> i64;
    }
}

pub fn pipe2(flags: OFlag) -> Result<(OwnedFd, OwnedFd)> {
    const O_BINARY: i32 = 0x8000;
    libc::fd::init();
    let mut fds = [0; 2];
    let cloexec = (flags & OFlag::O_CLOEXEC).bits();
    Errno::result(unsafe { sys::_pipe(fds.as_mut_ptr(), 65536, O_BINARY | cloexec) })?;
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

pub fn pipe() -> Result<(OwnedFd, OwnedFd)> {
    pipe2(OFlag::empty())
}

pub fn fsync(fd: impl AsFd) -> Result<()> {
    Errno::result(unsafe { sys::_commit(fd.as_fd().as_raw_fd()) }).map(drop)
}

#[repr(i32)]
#[derive(Clone, Copy, Debug)]
pub enum Whence {
    SeekSet = 0,
    SeekCur = 1,
    SeekEnd = 2,
}

pub fn lseek(fd: impl AsFd, offset: i64, whence: Whence) -> Result<i64> {
    let fd = fd.as_fd().as_raw_fd();
    // The UCRT does not notice that it can't seek in a pipe.
    if libc::metadata::stat_fd(fd).is_ok_and(|st| st.st_mode & libc::S_IFMT != libc::S_IFREG) {
        return Err(Errno::ESPIPE);
    }
    match unsafe { sys::_lseeki64(fd, offset, whence as i32) } {
        -1 => Err(Errno::last()),
        pos => Ok(pos),
    }
}

pub fn fchdir(fd: impl AsFd) -> Result<()> {
    let dir = dir::path_of_fd(fd.as_fd().as_raw_fd()).map_err(Errno::from_raw)?;
    std::env::set_current_dir(path::to_native(&dir)).map_err(|err| {
        Errno::from_raw(libc::errno::from_win32(
            err.raw_os_error().unwrap_or_default() as u32,
        ))
    })
}

pub fn mkdir<P: NixPath + ?Sized>(path: &P, _mode: Mode) -> Result<()> {
    let path = path.to_cstring()?;
    std::fs::create_dir(path::to_native(&path.to_string_lossy())).map_err(|err| {
        Errno::from_raw(libc::errno::from_win32(
            err.raw_os_error().unwrap_or_default() as u32,
        ))
    })
}

pub fn mkfifo<P: NixPath + ?Sized>(_path: &P, _mode: Mode) -> Result<()> {
    Err(Errno::ENOSYS)
}

/// Create a directory, where the X characters at the end of the template become unique.
pub fn mkdtemp<P: NixPath + ?Sized>(template: &P) -> Result<PathBuf> {
    use std::hash::{BuildHasher as _, RandomState};
    let template = template.to_cstring()?;
    let template = template.to_string_lossy();
    let prefix = template.trim_end_matches('X');
    loop {
        let unique = RandomState::new().hash_one(std::process::id()) as u32;
        let path = format!("{prefix}{unique:08x}");
        match mkdir(path.as_str(), Mode::empty()) {
            Err(Errno::EEXIST) => {}
            res => return res.map(|()| path.into()),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SysconfVar {
    CLK_TCK,
}

pub fn sysconf(_var: SysconfVar) -> Result<Option<i64>> {
    Ok(Some(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.into()))
}
