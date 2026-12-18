use crate::winstd::os::fd::{AsFd, AsRawFd as _, BorrowedFd};
use crate::{NixPath, Result, errno::Errno, unistd::Pid};
use fish_winposix_libc as libc;

pub mod stat {
    use super::*;
    use crate::fcntl::AtFlags;
    use fish_winposix_libc::{dir, metadata};
    use std::sync::atomic::{AtomicU32, Ordering};

    pub type FileStat = libc::stat;

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Mode: u32 {
            const S_IRWXU = 0o700;
            const S_IRUSR = 0o400;
            const S_IWUSR = 0o200;
            const S_IXUSR = 0o100;
            const S_IRWXG = 0o070;
            const S_IRGRP = 0o040;
            const S_IWGRP = 0o020;
            const S_IXGRP = 0o010;
            const S_IRWXO = 0o007;
            const S_IROTH = 0o004;
            const S_IWOTH = 0o002;
            const S_IXOTH = 0o001;
            const S_ISUID = 0o4000;
            const S_ISGID = 0o2000;
            const S_ISVTX = 0o1000;
        }
    }

    /// Windows has no such thing, but let the user set it nevertheless.
    pub fn umask(mode: Mode) -> Mode {
        static UMASK: AtomicU32 = AtomicU32::new(0o022);
        Mode::from_bits_truncate(UMASK.swap(mode.bits(), Ordering::Relaxed))
    }

    pub fn fstat(fd: impl AsFd) -> Result<FileStat> {
        metadata::stat_fd(fd.as_fd().as_raw_fd()).map_err(|()| Errno::last())
    }

    pub fn fstatat<P: NixPath + ?Sized>(
        dirfd: impl AsFd,
        path: &P,
        flags: AtFlags,
    ) -> Result<FileStat> {
        let dir = dir::path_of_fd(dirfd.as_fd().as_raw_fd()).map_err(Errno::from_raw)?;
        let path = path.to_cstring()?;
        let path = format!("{}/{}", dir.trim_end_matches('/'), path.to_string_lossy());
        metadata::stat_path(&path, !flags.contains(AtFlags::AT_SYMLINK_NOFOLLOW))
            .map_err(|()| Errno::last())
    }
}

pub mod statfs {
    use super::*;
    use fish_winposix_libc::path;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};

    pub struct FsType(pub i64);

    pub struct Statfs {
        is_remote: bool,
    }

    impl Statfs {
        pub fn filesystem_type(&self) -> FsType {
            const SMB_SUPER_MAGIC: i64 = 0x517B;
            FsType(if self.is_remote { SMB_SUPER_MAGIC } else { 0 })
        }
    }

    pub fn statfs<P: NixPath + ?Sized>(path: &P) -> Result<Statfs> {
        const DRIVE_REMOTE: u32 = 4;
        let path = path.to_cstring()?;
        let wide = path::to_wide(&path.to_string_lossy());
        let mut volume = [0u16; 1024];
        let ok =
            unsafe { GetVolumePathNameW(wide.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) };
        if ok == 0 {
            return Err(Errno::from_raw(libc::errno::last_win32()));
        }
        Ok(Statfs {
            is_remote: unsafe { GetDriveTypeW(volume.as_ptr()) } == DRIVE_REMOTE,
        })
    }
}

pub mod signal {
    use super::*;

    macro_rules! signals {
        ($($name:ident)*) => {
            #[repr(i32)]
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
            pub enum Signal {
                $($name = libc::$name,)*
            }
            impl Signal {
                pub const fn as_str(self) -> &'static str {
                    match self {
                        $(Self::$name => stringify!($name),)*
                    }
                }
            }
            impl TryFrom<i32> for Signal {
                type Error = Errno;
                fn try_from(sig: i32) -> Result<Self> {
                    match sig {
                        $(libc::$name => Ok(Self::$name),)*
                        _ => Err(Errno::EINVAL),
                    }
                }
            }
        };
    }
    signals! {
        SIGHUP SIGINT SIGQUIT SIGILL SIGTRAP SIGABRT SIGBUS SIGFPE SIGKILL SIGUSR1 SIGSEGV SIGUSR2
        SIGPIPE SIGALRM SIGTERM SIGCHLD SIGCONT SIGSTOP SIGTSTP SIGTTIN SIGTTOU SIGURG SIGXCPU
        SIGXFSZ SIGVTALRM SIGPROF SIGWINCH SIGIO SIGSYS
    }

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct SaFlags: i32 {
            const SA_SIGINFO = libc::SA_SIGINFO;
            const SA_RESTART = libc::SA_RESTART;
        }
    }

    #[derive(Clone, Copy, Debug)]
    pub enum SigmaskHow {
        SIG_BLOCK,
        SIG_UNBLOCK,
        SIG_SETMASK,
    }

    /// Masks have no effect, see `fish_winposix_libc::sigprocmask`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SigSet(u64);

    impl SigSet {
        pub fn empty() -> Self {
            Self(0)
        }
        pub fn all() -> Self {
            Self(!0)
        }
        pub fn add(&mut self, sig: Signal) {
            self.0 |= 1 << sig as i32;
        }
        pub fn remove(&mut self, sig: Signal) {
            self.0 &= !(1 << sig as i32);
        }
        pub fn contains(&self, sig: Signal) -> bool {
            self.0 & 1 << sig as i32 != 0
        }
        pub fn thread_get_mask() -> Result<Self> {
            Ok(Self::empty())
        }
        pub fn thread_set_mask(&self) -> Result<()> {
            Ok(())
        }
        pub fn thread_block(&self) -> Result<()> {
            Ok(())
        }
        pub fn thread_swap_mask(&self, _how: SigmaskHow) -> Result<Self> {
            Ok(Self::empty())
        }
    }

    #[derive(Clone, Copy, Debug)]
    pub enum SigHandler {
        SigDfl,
        SigIgn,
        Handler(extern "C" fn(i32)),
    }

    #[derive(Clone, Copy, Debug)]
    pub struct SigAction(libc::sigaction);

    impl SigAction {
        pub fn new(handler: SigHandler, flags: SaFlags, mask: SigSet) -> Self {
            Self(libc::sigaction {
                sa_sigaction: match handler {
                    SigHandler::SigDfl => libc::SIG_DFL,
                    SigHandler::SigIgn => libc::SIG_IGN,
                    SigHandler::Handler(func) => func as *const () as libc::sighandler_t,
                },
                sa_mask: mask.0,
                sa_flags: flags.bits(),
            })
        }
    }

    impl From<SigAction> for libc::sigaction {
        fn from(act: SigAction) -> Self {
            act.0
        }
    }

    pub fn sigprocmask(
        _how: SigmaskHow,
        _set: Option<&SigSet>,
        old: Option<&mut SigSet>,
    ) -> Result<()> {
        if let Some(old) = old {
            *old = SigSet::empty();
        }
        Ok(())
    }
    pub use sigprocmask as pthread_sigmask;

    pub fn kill(pid: Pid, sig: impl Into<Option<Signal>>) -> Result<()> {
        let sig = sig.into().map_or(0, |sig| sig as i32);
        Errno::result(unsafe { libc::kill(pid.as_raw(), sig) }).map(drop)
    }

    pub fn killpg(pgid: Pid, sig: impl Into<Option<Signal>>) -> Result<()> {
        kill(Pid::from_raw(-pgid.as_raw()), sig)
    }
}

pub mod wait {
    use super::{signal::Signal, *};

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct WaitPidFlag: i32 {
            const WNOHANG = libc::WNOHANG;
            const WUNTRACED = libc::WUNTRACED;
            const WCONTINUED = libc::WCONTINUED;
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum WaitStatus {
        Exited(Pid, i32),
        Signaled(Pid, Signal, bool),
        StillAlive,
    }

    pub fn waitpid(
        pid: impl Into<Option<Pid>>,
        options: Option<WaitPidFlag>,
    ) -> Result<WaitStatus> {
        let pid = pid.into().map_or(-1, Pid::as_raw);
        let options = options.map_or(0, |o| o.bits());
        let mut status = 0;
        let pid = Errno::result(unsafe { libc::waitpid(pid, &mut status, options) })?;
        if pid == 0 {
            return Ok(WaitStatus::StillAlive);
        }
        let pid = Pid::from_raw(pid);
        Ok(if libc::WIFSIGNALED(status) {
            WaitStatus::Signaled(pid, libc::WTERMSIG(status).try_into()?, false)
        } else {
            WaitStatus::Exited(pid, libc::WEXITSTATUS(status))
        })
    }
}

pub mod termios {
    use super::*;

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct InputFlags: u32 {
            const BRKINT = libc::BRKINT;
            const INPCK = libc::INPCK;
            const ISTRIP = libc::ISTRIP;
            const INLCR = libc::INLCR;
            const IGNCR = libc::IGNCR;
            const ICRNL = libc::ICRNL;
            const IXON = libc::IXON;
            const IXOFF = libc::IXOFF;
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct OutputFlags: u32 {
            const OPOST = libc::OPOST;
            const ONLCR = libc::ONLCR;
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct ControlFlags: u32 {
            const CS8 = libc::CS8;
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct LocalFlags: u32 {
            const ISIG = libc::ISIG;
            const ICANON = libc::ICANON;
            const ECHO = libc::ECHO;
            const ECHOE = libc::ECHOE;
            const FLUSHO = libc::FLUSHO;
            const IEXTEN = libc::IEXTEN;
        }
    }

    #[repr(usize)]
    #[derive(Clone, Copy, Debug)]
    pub enum SpecialCharacterIndices {
        VINTR = libc::VINTR,
        VQUIT = libc::VQUIT,
        VERASE = libc::VERASE,
        VEOF = libc::VEOF,
        VTIME = libc::VTIME,
        VMIN = libc::VMIN,
        VSUSP = libc::VSUSP,
    }

    #[derive(Clone, Copy, Debug)]
    pub enum SetArg {
        TCSANOW = libc::TCSANOW as isize,
        TCSADRAIN = libc::TCSADRAIN as isize,
        TCSAFLUSH = libc::TCSAFLUSH as isize,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Termios {
        pub input_flags: InputFlags,
        pub output_flags: OutputFlags,
        pub control_flags: ControlFlags,
        pub local_flags: LocalFlags,
        pub control_chars: [u8; libc::NCCS],
    }

    impl From<libc::termios> for Termios {
        fn from(tio: libc::termios) -> Self {
            Self {
                input_flags: InputFlags::from_bits_retain(tio.c_iflag),
                output_flags: OutputFlags::from_bits_retain(tio.c_oflag),
                control_flags: ControlFlags::from_bits_retain(tio.c_cflag),
                local_flags: LocalFlags::from_bits_retain(tio.c_lflag),
                control_chars: tio.c_cc,
            }
        }
    }

    impl From<Termios> for libc::termios {
        fn from(tio: Termios) -> Self {
            Self {
                c_iflag: tio.input_flags.bits(),
                c_oflag: tio.output_flags.bits(),
                c_cflag: tio.control_flags.bits(),
                c_lflag: tio.local_flags.bits(),
                c_cc: tio.control_chars,
            }
        }
    }

    pub fn tcgetattr(fd: impl AsFd) -> Result<Termios> {
        let mut tio = std::mem::MaybeUninit::uninit();
        Errno::result(unsafe { libc::tcgetattr(fd.as_fd().as_raw_fd(), tio.as_mut_ptr()) })?;
        Ok(unsafe { tio.assume_init() }.into())
    }

    pub fn tcsetattr(fd: impl AsFd, when: SetArg, tio: &Termios) -> Result<()> {
        let tio = tio.clone().into();
        Errno::result(unsafe { libc::tcsetattr(fd.as_fd().as_raw_fd(), when as i32, &tio) })
            .map(drop)
    }
}

pub mod time {
    use std::time::Duration;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TimeSpec(Duration);

    impl TimeSpec {
        pub fn from_duration(duration: Duration) -> Self {
            Self(duration)
        }
        pub(crate) fn duration(self) -> Duration {
            self.0
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TimeVal {
        pub(crate) sec: i64,
        pub(crate) usec: i64,
    }

    impl TimeVal {
        pub const fn tv_sec(&self) -> i64 {
            self.sec
        }
        pub const fn tv_usec(&self) -> i64 {
            self.usec
        }
    }
}

pub mod select {
    use super::{signal::SigSet, time::TimeSpec, *};
    use fish_winposix_libc::fd::{poll_impl, pollfd};

    #[derive(Clone, Default)]
    pub struct FdSet<'fd>(Vec<BorrowedFd<'fd>>);

    impl<'fd> FdSet<'fd> {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn insert(&mut self, fd: BorrowedFd<'fd>) {
            self.0.push(fd);
        }
        pub fn contains(&self, fd: BorrowedFd<'fd>) -> bool {
            self.0.iter().any(|f| f.as_raw_fd() == fd.as_raw_fd())
        }
    }

    /// Only supports waiting for reading, with all signals blocked.
    pub fn pselect<'a, 'fd: 'a>(
        _nfds: Option<i32>,
        readfds: impl Into<Option<&'a mut FdSet<'fd>>>,
        writefds: Option<&mut FdSet<'fd>>,
        errorfds: Option<&mut FdSet<'fd>>,
        timeout: &TimeSpec,
        _sigmask: &SigSet,
    ) -> Result<i32> {
        assert!(writefds.is_none() && errorfds.is_none());
        let Some(readfds) = readfds.into() else {
            return Ok(0);
        };
        let mut fds: Vec<_> = readfds
            .0
            .iter()
            .map(|fd| pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let count = Errno::result(poll_impl(&mut fds, Some(timeout.duration()), false))?;
        let mut ready = fds.iter().map(|fd| fd.revents != 0);
        readfds.0.retain(|_| ready.next().unwrap());
        Ok(count)
    }
}

pub mod resource {
    use super::{time::TimeVal, *};
    use fish_winposix_libc::misc::{rusage, rusage_children, rusage_self, timeval};

    #[repr(i32)]
    #[derive(Clone, Copy, Debug)]
    pub enum Resource {
        RLIMIT_CPU = libc::RLIMIT_CPU,
        RLIMIT_FSIZE = libc::RLIMIT_FSIZE,
        RLIMIT_DATA = libc::RLIMIT_DATA,
        RLIMIT_STACK = libc::RLIMIT_STACK,
        RLIMIT_CORE = libc::RLIMIT_CORE,
        RLIMIT_NOFILE = libc::RLIMIT_NOFILE,
        RLIMIT_AS = libc::RLIMIT_AS,
    }

    /// Windows has no resource limits for a running process. As in Cygwin, the limits are only
    /// remembered, with the rules of POSIX for changing them.
    static LIMITS: std::sync::Mutex<[(u64, u64); 10]> =
        std::sync::Mutex::new([(libc::RLIM_INFINITY, libc::RLIM_INFINITY); 10]);

    pub fn getrlimit(resource: Resource) -> Result<(u64, u64)> {
        Ok(LIMITS.lock().unwrap()[resource as usize])
    }
    pub fn setrlimit(resource: Resource, soft: u64, hard: u64) -> Result<()> {
        let mut limits = LIMITS.lock().unwrap();
        let limit = &mut limits[resource as usize];
        if soft > hard {
            return Err(Errno::EINVAL);
        }
        if hard > limit.1 {
            return Err(Errno::EPERM);
        }
        *limit = (soft, hard);
        Ok(())
    }

    #[derive(Clone, Copy, Debug)]
    pub enum UsageWho {
        RUSAGE_SELF,
        RUSAGE_CHILDREN,
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Usage(rusage);

    impl AsMut<rusage> for Usage {
        fn as_mut(&mut self) -> &mut rusage {
            &mut self.0
        }
    }

    impl Usage {
        pub fn user_time(&self) -> TimeVal {
            to_timeval(self.0.ru_utime)
        }
        pub fn system_time(&self) -> TimeVal {
            to_timeval(self.0.ru_stime)
        }
        /// In KiB.
        pub fn max_rss(&self) -> i64 {
            self.0.ru_maxrss
        }
        pub fn signals(&self) -> i64 {
            0
        }
    }

    fn to_timeval(time: timeval) -> TimeVal {
        TimeVal {
            sec: time.tv_sec,
            usec: time.tv_usec,
        }
    }

    pub fn getrusage(who: UsageWho) -> Result<Usage> {
        Ok(Usage(match who {
            UsageWho::RUSAGE_SELF => rusage_self(),
            UsageWho::RUSAGE_CHILDREN => rusage_children(),
        }))
    }
}

pub mod mman {
    use super::*;
    use std::{alloc, ffi::c_void, num::NonZeroUsize, ptr::NonNull};

    bitflags::bitflags! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct ProtFlags: i32 {
            const PROT_READ = 1;
            const PROT_WRITE = 2;
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct MapFlags: i32 {
            const MAP_PRIVATE = 2;
        }
    }

    fn layout(len: usize) -> alloc::Layout {
        alloc::Layout::from_size_align(len, 16).unwrap()
    }

    pub unsafe fn mmap_anonymous(
        _addr: Option<NonZeroUsize>,
        len: NonZeroUsize,
        _prot: ProtFlags,
        _flags: MapFlags,
    ) -> Result<NonNull<c_void>> {
        let ptr = unsafe { alloc::alloc_zeroed(layout(len.get())) };
        NonNull::new(ptr.cast()).ok_or(Errno::ENOMEM)
    }

    /// Copies the contents: Windows refuses to replace files that are mapped, but that's how fish
    /// saves its history.
    pub unsafe fn mmap(
        _addr: Option<NonZeroUsize>,
        len: NonZeroUsize,
        prot: ProtFlags,
        flags: MapFlags,
        file: impl AsFd,
        offset: i64,
    ) -> Result<NonNull<c_void>> {
        use crate::unistd::{Whence, lseek, read};
        let file = file.as_fd();
        let old_pos = lseek(file, 0, Whence::SeekCur)?;
        lseek(file, offset, Whence::SeekSet)?;
        let region = unsafe { mmap_anonymous(None, len, prot, flags) }?;
        let mut rest =
            unsafe { std::slice::from_raw_parts_mut(region.as_ptr().cast::<u8>(), len.get()) };
        while !rest.is_empty() {
            match read(file, rest) {
                Ok(0) => break,
                Ok(amt) => rest = &mut rest[amt..],
                Err(err) => {
                    _ = unsafe { munmap(region, len.get()) };
                    return Err(err);
                }
            }
        }
        lseek(file, old_pos, Whence::SeekSet)?;
        Ok(region)
    }

    pub unsafe fn munmap(addr: NonNull<c_void>, len: usize) -> Result<()> {
        unsafe { alloc::dealloc(addr.as_ptr().cast(), layout(len)) };
        Ok(())
    }
}
