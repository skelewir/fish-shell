//! Constants and plain types. Values follow Linux unless the UCRT prescribes them.
use crate::{c_int, c_uint};

pub type pid_t = i32;
pub type mode_t = u32;
pub type ino_t = u64;
pub type dev_t = u64;
pub type uid_t = u32;
pub type gid_t = u32;
pub type off_t = i64;
pub type nfds_t = u32;
pub type rlim_t = u64;
pub type pthread_t = usize;

pub const STDIN_FILENO: c_int = 0;
pub const STDOUT_FILENO: c_int = 1;
pub const STDERR_FILENO: c_int = 2;
pub const PATH_MAX: c_int = 4096;

pub const ELOOP: c_int = 114;
pub const ENOTSUP: c_int = 129;

// open(); the low bits are UCRT values.
pub const O_RDONLY: c_int = 0;
pub const O_WRONLY: c_int = 1;
pub const O_RDWR: c_int = 2;
pub const O_ACCMODE: c_int = 3;
pub const O_APPEND: c_int = 0x8;
pub const O_CLOEXEC: c_int = 0x80;
pub const O_CREAT: c_int = 0x100;
pub const O_TRUNC: c_int = 0x200;
pub const O_EXCL: c_int = 0x400;
pub const O_NONBLOCK: c_int = 0x10_0000;
pub const O_DIRECTORY: c_int = 0x20_0000;
pub const O_NOCTTY: c_int = 0x40_0000;

pub const F_OK: c_int = 0;
pub const X_OK: c_int = 1;
pub const W_OK: c_int = 2;
pub const R_OK: c_int = 4;

pub const F_DUPFD: c_int = 0;
pub const F_GETFD: c_int = 1;
pub const F_SETFD: c_int = 2;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;
pub const F_DUPFD_CLOEXEC: c_int = 1030;
pub const FD_CLOEXEC: c_int = 1;

pub const LOCK_SH: c_int = 1;
pub const LOCK_EX: c_int = 2;
pub const LOCK_NB: c_int = 4;
pub const LOCK_UN: c_int = 8;

pub const S_IFMT: mode_t = 0o170_000;
pub const S_IFSOCK: mode_t = 0o140_000;
pub const S_IFLNK: mode_t = 0o120_000;
pub const S_IFREG: mode_t = 0o100_000;
pub const S_IFBLK: mode_t = 0o060_000;
pub const S_IFDIR: mode_t = 0o040_000;
pub const S_IFCHR: mode_t = 0o020_000;
pub const S_IFIFO: mode_t = 0o010_000;
pub const S_ISUID: mode_t = 0o4000;
pub const S_ISGID: mode_t = 0o2000;
pub const S_ISVTX: mode_t = 0o1000;

pub const DT_FIFO: u8 = 1;
pub const DT_CHR: u8 = 2;
pub const DT_DIR: u8 = 4;
pub const DT_BLK: u8 = 6;
pub const DT_REG: u8 = 8;
pub const DT_LNK: u8 = 10;
pub const DT_SOCK: u8 = 12;

pub const POLLIN: i16 = 1;
pub const POLLHUP: i16 = 0x10;
pub const POLLNVAL: i16 = 0x20;

pub const SIGHUP: c_int = 1;
pub const SIGINT: c_int = 2;
pub const SIGQUIT: c_int = 3;
pub const SIGILL: c_int = 4;
pub const SIGTRAP: c_int = 5;
pub const SIGABRT: c_int = 6;
pub const SIGIOT: c_int = SIGABRT;
pub const SIGBUS: c_int = 7;
pub const SIGFPE: c_int = 8;
pub const SIGKILL: c_int = 9;
pub const SIGUSR1: c_int = 10;
pub const SIGSEGV: c_int = 11;
pub const SIGUSR2: c_int = 12;
pub const SIGPIPE: c_int = 13;
pub const SIGALRM: c_int = 14;
pub const SIGTERM: c_int = 15;
pub const SIGCHLD: c_int = 17;
pub const SIGCONT: c_int = 18;
pub const SIGSTOP: c_int = 19;
pub const SIGTSTP: c_int = 20;
pub const SIGTTIN: c_int = 21;
pub const SIGTTOU: c_int = 22;
pub const SIGURG: c_int = 23;
pub const SIGXCPU: c_int = 24;
pub const SIGXFSZ: c_int = 25;
pub const SIGVTALRM: c_int = 26;
pub const SIGPROF: c_int = 27;
pub const SIGWINCH: c_int = 28;
pub const SIGIO: c_int = 29;
pub const SIGSYS: c_int = 31;

pub const SIG_DFL: crate::sighandler_t = 0;
pub const SIG_IGN: crate::sighandler_t = 1;
pub const SA_SIGINFO: c_int = 4;
pub const SA_RESTART: c_int = 0x1000_0000;
pub const SIG_BLOCK: c_int = 0;
pub const SIG_UNBLOCK: c_int = 1;
pub const SIG_SETMASK: c_int = 2;

pub const WNOHANG: c_int = 1;
pub const WUNTRACED: c_int = 2;
pub const WCONTINUED: c_int = 8;
pub const fn WTERMSIG(s: c_int) -> c_int {
    s & 0x7f
}
pub const fn WIFEXITED(s: c_int) -> bool {
    WTERMSIG(s) == 0
}
pub const fn WEXITSTATUS(s: c_int) -> c_int {
    (s >> 8) & 0xff
}
pub const fn WIFSTOPPED(s: c_int) -> bool {
    (s & 0xff) == 0x7f
}
pub const fn WSTOPSIG(s: c_int) -> c_int {
    (s >> 8) & 0xff
}
pub const fn WIFCONTINUED(s: c_int) -> bool {
    s == 0xffff
}
pub const fn WIFSIGNALED(s: c_int) -> bool {
    ((s & 0x7f) + 1) as i8 >= 2
}

pub const POSIX_SPAWN_SETPGROUP: c_int = 2;
pub const POSIX_SPAWN_SETSIGDEF: c_int = 4;
pub const POSIX_SPAWN_SETSIGMASK: c_int = 8;

pub const VINTR: usize = 0;
pub const VQUIT: usize = 1;
pub const VERASE: usize = 2;
pub const VKILL: usize = 3;
pub const VEOF: usize = 4;
pub const VTIME: usize = 5;
pub const VMIN: usize = 6;
pub const VSTART: usize = 8;
pub const VSTOP: usize = 9;
pub const VSUSP: usize = 10;
pub const VEOL: usize = 11;
pub const NCCS: usize = 20;
pub const _POSIX_VDISABLE: u8 = 0;
pub const BRKINT: c_uint = 0o2;
pub const INPCK: c_uint = 0o20;
pub const ISTRIP: c_uint = 0o40;
pub const INLCR: c_uint = 0o100;
pub const IGNCR: c_uint = 0o200;
pub const ICRNL: c_uint = 0o400;
pub const IXON: c_uint = 0o2000;
pub const IXOFF: c_uint = 0o10000;
pub const OPOST: c_uint = 0o1;
pub const ONLCR: c_uint = 0o4;
pub const CS8: c_uint = 0o60;
pub const ISIG: c_uint = 0o1;
pub const ICANON: c_uint = 0o2;
pub const ECHO: c_uint = 0o10;
pub const ECHOE: c_uint = 0o20;
pub const FLUSHO: c_uint = 0o10000;
pub const IEXTEN: c_uint = 0o100_000;
pub const TCSANOW: c_int = 0;
pub const TCSADRAIN: c_int = 1;
pub const TCSAFLUSH: c_int = 2;
pub const TIOCGWINSZ: c_int = 0x5413;

pub const RLIMIT_CPU: c_int = 0;
pub const RLIMIT_FSIZE: c_int = 1;
pub const RLIMIT_DATA: c_int = 2;
pub const RLIMIT_STACK: c_int = 3;
pub const RLIMIT_CORE: c_int = 4;
pub const RLIMIT_NOFILE: c_int = 7;
pub const RLIMIT_AS: c_int = 9;
pub const RLIM_INFINITY: rlim_t = rlim_t::MAX;

pub const LC_MESSAGES: c_int = 1729; // Not a UCRT category; see setlocale().
pub const _CS_PATH: c_int = 0;
pub const _SC_ARG_MAX: c_int = 0;
pub const _SC_CLK_TCK: c_int = 2;
