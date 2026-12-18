//! Signals. They are only delivered within this process; their sources are console events, exiting
//! child processes and fish itself. Handlers run on whatever thread noticed the event, and then
//! interrupt the blocking calls of the main thread.
use crate::{fd, process, *};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicI32, AtomicUsize, Ordering},
    },
    thread::ThreadId,
    time::Duration,
};
use windows_sys::{
    Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
    core::BOOL,
};

pub type sigset_t = u64;

#[repr(C)]
pub struct siginfo_t {
    pub si_signo: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct sigaction {
    pub sa_sigaction: sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_flags: c_int,
}

const NSIG: usize = 64;

/// The handler and its flags, for each signal.
static HANDLERS: [(AtomicUsize, AtomicI32); NSIG] =
    [const { (AtomicUsize::new(SIG_DFL), AtomicI32::new(0)) }; NSIG];

/// Counts the signals for which a handler has run.
pub(crate) static DELIVERED: AtomicUsize = AtomicUsize::new(0);

static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();

pub(crate) fn init() {
    _ = MAIN_THREAD.set(std::thread::current().id());
    unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) };
}

pub(crate) fn is_main_thread() -> bool {
    MAIN_THREAD.get() == Some(&std::thread::current().id())
}

unsafe extern "system" fn console_ctrl_handler(event: u32) -> BOOL {
    match event {
        // All processes of the console receive this, but a POSIX terminal only sends it to the
        // foreground process group.
        CTRL_C_EVENT | CTRL_BREAK_EVENT if !process::is_foreground() => 1,
        CTRL_C_EVENT => deliver_or_default(SIGINT),
        CTRL_BREAK_EVENT => deliver_or_default(SIGQUIT),
        _ => {
            let handled = deliver_or_default(SIGHUP);
            if handled != 0 {
                // The process is terminated once we return. Give it time to save the history.
                std::thread::sleep(Duration::from_secs(4));
            }
            handled
        }
    }
}

/// Return FALSE if the default action (termination) should be performed.
fn deliver_or_default(sig: c_int) -> BOOL {
    if HANDLERS[sig as usize].0.load(Ordering::SeqCst) == SIG_DFL {
        return 0;
    }
    deliver(sig);
    1
}

/// Run the handler, if there is any.
pub(crate) fn deliver(sig: c_int) {
    let (handler, flags) = &HANDLERS[sig as usize];
    let handler = handler.load(Ordering::SeqCst);
    if handler == SIG_DFL || handler == SIG_IGN {
        return;
    }
    if flags.load(Ordering::SeqCst) & SA_SIGINFO != 0 {
        let handler: extern "C" fn(c_int, *mut siginfo_t, *mut c_void) =
            unsafe { std::mem::transmute(handler) };
        let mut info = siginfo_t { si_signo: sig };
        handler(sig, &mut info, std::ptr::null_mut());
    } else {
        let handler: extern "C" fn(c_int) = unsafe { std::mem::transmute(handler) };
        handler(sig);
    }
    DELIVERED.fetch_add(1, Ordering::SeqCst);
    fd::wake_pollers();
}

pub unsafe fn sigaction(sig: c_int, act: *const sigaction, oact: *mut sigaction) -> c_int {
    fd::init();
    if !(1..NSIG as c_int).contains(&sig) {
        return errno::fail(EINVAL);
    }
    let (handler, flags) = &HANDLERS[sig as usize];
    if !oact.is_null() {
        unsafe {
            oact.write(crate::sigaction {
                sa_sigaction: handler.load(Ordering::SeqCst),
                sa_mask: 0,
                sa_flags: flags.load(Ordering::SeqCst),
            });
        }
    }
    if let Some(act) = unsafe { act.as_ref() } {
        flags.store(act.sa_flags, Ordering::SeqCst);
        handler.store(act.sa_sigaction, Ordering::SeqCst);
    }
    0
}

pub unsafe fn signal(sig: c_int, handler: sighandler_t) -> sighandler_t {
    let mut old: crate::sigaction = unsafe { std::mem::zeroed() };
    let act = crate::sigaction {
        sa_sigaction: handler,
        sa_mask: 0,
        sa_flags: 0,
    };
    unsafe { sigaction(sig, &act, &mut old) };
    old.sa_sigaction
}

pub unsafe fn raise(sig: c_int) -> c_int {
    if HANDLERS[sig as usize].0.load(Ordering::SeqCst) != SIG_DFL {
        deliver(sig);
        return 0;
    }
    match sig {
        SIGCHLD | SIGCONT | SIGURG | SIGWINCH | SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU => 0,
        _ => unsafe { _exit(process::exit_code_for_signal(sig)) },
    }
}

pub unsafe fn pthread_kill(_thread: pthread_t, sig: c_int) -> c_int {
    unsafe { raise(sig) }
}

pub unsafe fn sigemptyset(set: *mut sigset_t) -> c_int {
    unsafe { set.write(0) };
    0
}

pub unsafe fn sigaddset(set: *mut sigset_t, sig: c_int) -> c_int {
    unsafe { *set |= 1 << sig };
    0
}

/// Signal masks are not supported. That's fine since handlers never interrupt a running thread.
pub unsafe fn sigprocmask(_how: c_int, _set: *const sigset_t, old: *mut sigset_t) -> c_int {
    if !old.is_null() {
        unsafe { old.write(0) };
    }
    0
}
