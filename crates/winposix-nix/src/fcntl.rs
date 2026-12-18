use crate::{
    NixPath, Result,
    errno::Errno,
    sys::stat::Mode,
    winstd::os::fd::{AsFd, AsRawFd as _, FromRawFd as _, OwnedFd, RawFd},
};
use fish_winposix_libc as libc;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct OFlag: i32 {
        const O_RDONLY = libc::O_RDONLY;
        const O_WRONLY = libc::O_WRONLY;
        const O_RDWR = libc::O_RDWR;
        const O_APPEND = libc::O_APPEND;
        const O_CREAT = libc::O_CREAT;
        const O_TRUNC = libc::O_TRUNC;
        const O_EXCL = libc::O_EXCL;
        const O_CLOEXEC = libc::O_CLOEXEC;
        const O_NONBLOCK = libc::O_NONBLOCK;
        const O_DIRECTORY = libc::O_DIRECTORY;
        const O_NOCTTY = libc::O_NOCTTY;
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct AtFlags: i32 {
        const AT_SYMLINK_NOFOLLOW = 0x100;
    }
}

pub enum FcntlArg {
    F_DUPFD(RawFd),
    F_DUPFD_CLOEXEC(RawFd),
    F_GETFD,
    F_GETFL,
    F_SETFL(OFlag),
}

pub fn fcntl(fd: impl AsFd, arg: FcntlArg) -> Result<i32> {
    let (cmd, arg) = match arg {
        FcntlArg::F_DUPFD(min) => (libc::F_DUPFD, min),
        FcntlArg::F_DUPFD_CLOEXEC(min) => (libc::F_DUPFD_CLOEXEC, min),
        FcntlArg::F_GETFD => (libc::F_GETFD, 0),
        FcntlArg::F_GETFL => (libc::F_GETFL, 0),
        FcntlArg::F_SETFL(flags) => (libc::F_SETFL, flags.bits()),
    };
    Errno::result(unsafe { libc::fcntl(fd.as_fd().as_raw_fd(), cmd, arg) })
}

pub fn open<P: NixPath + ?Sized>(path: &P, flags: OFlag, _mode: Mode) -> Result<OwnedFd> {
    let path = path.to_cstring()?;
    let fd = Errno::result(unsafe { libc::open(path.as_ptr(), flags.bits()) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
