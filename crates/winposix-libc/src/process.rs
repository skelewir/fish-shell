//! Processes. Windows cannot fork(), so external commands are started by posix_spawn().
//!
//! Process groups are only known to this process. They decide who receives a signal that fish
//! sends, and whether fish reacts to ctrl-c (see `signals`).
use crate::{errno, fd, metadata, path, signals, *};
use std::{
    collections::HashMap,
    ffi::CStr,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::*, Threading::*},
};

struct Child {
    process: usize,
    /// Contains the process and its descendants, so that all of them can be killed.
    job: usize,
    wait: usize,
    pgid: pid_t,
    /// The signal with which we killed it.
    killed_by: Option<c_int>,
}

static CHILDREN: LazyLock<Mutex<HashMap<pid_t, Child>>> = LazyLock::new(Mutex::default);

/// The process group which owns the terminal, or 0 for our own.
static FOREGROUND: AtomicI32 = AtomicI32::new(0);

/// User and kernel time of the children we have waited for, in units of 100 nanoseconds.
pub(crate) static CHILD_TIMES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;
const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
const STATUS_STACK_BUFFER_OVERRUN: u32 = 0xC000_0409; // abort()
const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
const STATUS_INTEGER_DIVIDE_BY_ZERO: u32 = 0xC000_0094;

pub(crate) fn exit_code_for_signal(sig: c_int) -> c_int {
    match sig {
        SIGINT => STATUS_CONTROL_C_EXIT as c_int,
        _ => 128 + sig,
    }
}

/// The status for waitpid() from the exit code of a Windows process.
fn wait_status(code: u32) -> c_int {
    match code {
        STATUS_CONTROL_C_EXIT => SIGINT,
        STATUS_ACCESS_VIOLATION => SIGSEGV,
        STATUS_STACK_BUFFER_OVERRUN => SIGABRT,
        STATUS_ILLEGAL_INSTRUCTION => SIGILL,
        STATUS_INTEGER_DIVIDE_BY_ZERO => SIGFPE,
        // Only 8 bits are available. Don't turn a failure into success.
        _ if code != 0 && code & 0xff == 0 => 1 << 8,
        _ => ((code & 0xff) as c_int) << 8,
    }
}

fn own_pid() -> pid_t {
    std::process::id() as pid_t
}

pub unsafe fn getpid() -> pid_t {
    own_pid()
}

pub unsafe fn getpgrp() -> pid_t {
    own_pid()
}

pub(crate) fn is_foreground() -> bool {
    [0, own_pid()].contains(&FOREGROUND.load(Ordering::SeqCst))
}

pub unsafe fn tcgetpgrp(fd: c_int) -> pid_t {
    if unsafe { fd::isatty(fd) } == 0 {
        return errno::fail(ENOTTY);
    }
    match FOREGROUND.load(Ordering::SeqCst) {
        0 => own_pid(),
        pgid => pgid,
    }
}

pub unsafe fn tcsetpgrp(fd: c_int, pgid: pid_t) -> c_int {
    if unsafe { fd::isatty(fd) } == 0 {
        return errno::fail(ENOTTY);
    }
    FOREGROUND.store(pgid, Ordering::SeqCst);
    0
}

pub unsafe fn getpgid(pid: pid_t) -> pid_t {
    if pid == 0 || pid == own_pid() {
        return own_pid();
    }
    match CHILDREN.lock().unwrap().get(&pid) {
        Some(child) => child.pgid,
        None => errno::fail(ESRCH),
    }
}

pub unsafe fn setpgid(pid: pid_t, pgid: pid_t) -> c_int {
    if pid == 0 || pid == own_pid() {
        return 0;
    }
    match CHILDREN.lock().unwrap().get_mut(&pid) {
        Some(child) => {
            child.pgid = if pgid == 0 { pid } else { pgid };
            0
        }
        None => errno::fail(ESRCH),
    }
}

pub unsafe fn fork() -> pid_t {
    errno::fail(ENOSYS)
}

pub unsafe fn _exit(code: c_int) -> ! {
    console::restore();
    unsafe { ExitProcess(code as u32) }
}

/// Negative pids are process groups.
pub unsafe fn kill(pid: pid_t, sig: c_int) -> c_int {
    if [0, own_pid(), -own_pid()].contains(&pid) {
        return if sig == 0 {
            0
        } else {
            unsafe { signals::raise(sig) }
        };
    }
    let mut children = CHILDREN.lock().unwrap();
    let mut found = false;
    for (child_pid, child) in children.iter_mut() {
        if pid != *child_pid && pid != -child.pgid {
            continue;
        }
        found = true;
        if is_fatal(sig) {
            child.killed_by.get_or_insert(sig);
            unsafe { TerminateJobObject(child.job as HANDLE, exit_code_for_signal(sig) as u32) };
        }
    }
    if found {
        return 0;
    }
    drop(children);
    if pid < 0 {
        return errno::fail(ESRCH);
    }
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid as u32) };
    if h.is_null() {
        let err = unsafe { GetLastError() };
        return errno::fail(if err == ERROR_ACCESS_DENIED {
            EPERM
        } else {
            ESRCH
        });
    }
    if is_fatal(sig) {
        unsafe { TerminateProcess(h, exit_code_for_signal(sig) as u32) };
    }
    unsafe { CloseHandle(h) };
    0
}

/// Other processes cannot handle signals, so all we can do is to perform the default action.
fn is_fatal(sig: c_int) -> bool {
    !matches!(
        sig,
        0 | SIGCHLD | SIGCONT | SIGURG | SIGWINCH | SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU
    )
}

/// `pid` can be a positive pid, -1 for any child or a negative process group.
pub unsafe fn waitpid(pid: pid_t, status: *mut c_int, options: c_int) -> pid_t {
    loop {
        let mut children = CHILDREN.lock().unwrap();
        let candidates: Vec<_> = children
            .iter()
            .filter(|(p, c)| pid == -1 || **p == pid || -c.pgid == pid)
            .map(|(p, c)| (*p, c.process as HANDLE))
            .collect();
        if candidates.is_empty() {
            return errno::fail(ECHILD);
        }
        let exited = candidates
            .iter()
            .find(|(_, h)| unsafe { WaitForSingleObject(*h, 0) } == WAIT_OBJECT_0);
        if let Some(&(pid, h)) = exited {
            let child = children.remove(&pid).unwrap();
            drop(children);
            let mut code = 0;
            unsafe { GetExitCodeProcess(h, &mut code) };
            if let Some((user, kernel)) = process_times(h) {
                CHILD_TIMES[0].fetch_add(user, Ordering::Relaxed);
                CHILD_TIMES[1].fetch_add(kernel, Ordering::Relaxed);
            }
            unsafe {
                UnregisterWait(child.wait as HANDLE);
                CloseHandle(h);
                CloseHandle(child.job as HANDLE);
                if !status.is_null() {
                    status.write(child.killed_by.unwrap_or_else(|| wait_status(code)));
                }
            }
            return pid;
        }
        drop(children);
        if options & WNOHANG != 0 {
            return 0;
        }
        let handles: Vec<_> = candidates.iter().map(|(_, h)| *h).take(60).collect();
        fd::wait_any(&handles, Some(std::time::Duration::from_millis(50)));
    }
}

/// User and kernel time.
pub(crate) fn process_times(h: HANDLE) -> Option<(u64, u64)> {
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, exited, kernel, user] = &mut times;
    if unsafe { GetProcessTimes(h, created, exited, kernel, user) } == 0 {
        return None;
    }
    let value = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Some((value(user), value(kernel)))
}

#[derive(Default)]
pub struct posix_spawnattr_t {
    flags: c_short,
    pgroup: pid_t,
    sigmask: sigset_t,
}

enum FileAction {
    Close(c_int),
    Dup2(c_int, c_int),
}

#[derive(Default)]
pub struct posix_spawn_file_actions_t(Vec<FileAction>);

pub unsafe fn posix_spawnattr_init(attr: *mut posix_spawnattr_t) -> c_int {
    unsafe { attr.write(Default::default()) };
    0
}
pub unsafe fn posix_spawnattr_destroy(_attr: *mut posix_spawnattr_t) -> c_int {
    0
}
pub unsafe fn posix_spawnattr_setflags(attr: *mut posix_spawnattr_t, flags: c_short) -> c_int {
    unsafe { (*attr).flags = flags };
    0
}
pub unsafe fn posix_spawnattr_setpgroup(attr: *mut posix_spawnattr_t, pgroup: pid_t) -> c_int {
    unsafe { (*attr).pgroup = pgroup };
    0
}
pub unsafe fn posix_spawnattr_setsigdefault(
    _attr: *mut posix_spawnattr_t,
    _set: *const sigset_t,
) -> c_int {
    0
}
pub unsafe fn posix_spawnattr_setsigmask(
    attr: *mut posix_spawnattr_t,
    set: *const sigset_t,
) -> c_int {
    unsafe { (*attr).sigmask = *set };
    0
}
pub unsafe fn posix_spawn_file_actions_init(acts: *mut posix_spawn_file_actions_t) -> c_int {
    unsafe { acts.write(Default::default()) };
    0
}
pub unsafe fn posix_spawn_file_actions_destroy(acts: *mut posix_spawn_file_actions_t) -> c_int {
    unsafe { (*acts).0.clear() };
    0
}
pub unsafe fn posix_spawn_file_actions_addclose(
    acts: *mut posix_spawn_file_actions_t,
    fd: c_int,
) -> c_int {
    unsafe { &mut *acts }.0.push(FileAction::Close(fd));
    0
}
pub unsafe fn posix_spawn_file_actions_adddup2(
    acts: *mut posix_spawn_file_actions_t,
    src: c_int,
    dst: c_int,
) -> c_int {
    unsafe { &mut *acts }.0.push(FileAction::Dup2(src, dst));
    0
}

unsafe fn string_array(mut ptr: *const *const c_char) -> Vec<String> {
    let mut res = vec![];
    unsafe {
        while !(*ptr).is_null() {
            res.push(CStr::from_ptr(*ptr).to_string_lossy().into_owned());
            ptr = ptr.add(1);
        }
    }
    res
}

/// Returns an errno value.
pub unsafe fn posix_spawn(
    pid: *mut pid_t,
    path: *const c_char,
    actions: *const posix_spawn_file_actions_t,
    attr: *const posix_spawnattr_t,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    let attr = unsafe { &*attr };
    let pgid = (c_int::from(attr.flags) & POSIX_SPAWN_SETPGROUP != 0).then_some(attr.pgroup);
    let result = unsafe {
        spawn(
            &path::cstr(CStr::from_ptr(path)),
            string_array(argv.cast()),
            string_array(envp.cast()),
            &(*actions).0,
            pgid,
            attr.sigmask & (1 << SIGINT) != 0,
        )
    };
    match result {
        Ok(child) => {
            unsafe { pid.write(child) };
            0
        }
        Err(err) => err,
    }
}

/// Run the program and exit with its status. This only returns on failure.
pub unsafe fn execve(
    path: *const c_char,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    let result = unsafe {
        spawn(
            &path::cstr(CStr::from_ptr(path)),
            string_array(argv),
            string_array(envp),
            &[],
            None,
            false,
        )
    };
    let child = match result {
        Ok(child) => child,
        Err(err) => return errno::fail(err),
    };
    // From now on, the terminal and the signals belong to the child.
    FOREGROUND.store(child, Ordering::SeqCst);
    for fd in 0..=2 {
        // Let other processes see EOF when the child closes these.
        unsafe { fd::close(fd) };
    }
    let mut status = 0;
    while unsafe { waitpid(child, &mut status, 0) } != child {}
    let code = if WIFSIGNALED(status) {
        exit_code_for_signal(WTERMSIG(status))
    } else {
        WEXITSTATUS(status)
    };
    unsafe { ExitProcess(code as u32) }
}

/// The program that has to be started in order to run a file.
struct Program {
    /// Native path.
    exe: String,
    args: Vec<String>,
    is_batch: bool,
    /// Whether the program understands our paths, so that they need no translation.
    posix_paths: bool,
}

fn env_value<'a>(env: &'a [String], name: &str) -> Option<&'a str> {
    env.iter()
        .find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='))
}

/// Whether the program uses the MSYS runtime, as the tools of Git for Windows do.
fn is_msys_program(exe: &str) -> bool {
    std::path::Path::new(exe)
        .parent()
        .is_some_and(|dir| dir.join("msys-2.0.dll").exists())
}

fn look_up(name: &str, env: &[String]) -> Option<String> {
    env_value(env, "PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| !dir.is_empty())
        .map(|dir| format!("{dir}/{name}"))
        .find(|candidate| {
            metadata::stat_path(candidate, true).is_ok_and(|st| st.is_executable_file())
        })
}

fn resolve_program(
    posix_path: &str,
    argv: Vec<String>,
    env: &[String],
    depth: usize,
) -> Result<Program, c_int> {
    let st = metadata::stat_path(posix_path, true).map_err(|()| errno::get())?;
    if st.st_mode & S_IFMT == S_IFDIR {
        return Err(EACCES);
    }
    let exe = metadata::find_executable(&path::to_native(posix_path));
    let ours = std::env::current_exe().ok();
    // fish.exe that runs a busybox applet (argv[0] is the applet) is a native program.
    let stem = |path: &str| {
        let path = std::path::Path::new(path);
        path.file_stem().map(|stem| stem.to_ascii_lowercase())
    };
    let is_ours = ours.as_deref() == Some(std::path::Path::new(&exe))
        && argv.first().and_then(|name| stem(name)) == stem(&exe);
    // MSYS programs use the same paths as we do, and they do not know NUL.
    let posix_paths = is_ours || is_msys_program(&exe);
    let program = |is_batch, args: Vec<String>| Program {
        exe: exe.clone(),
        args,
        is_batch,
        posix_paths,
    };
    match metadata::executable_kind(&exe) {
        Some(metadata::ExecutableKind::Binary) => {
            let mut args = argv;
            // cmd.exe mistakes forward slashes in its own name for options.
            if let Some(name) = args.first_mut().filter(|name| name.contains('/')) {
                *name = path::to_native(name);
            }
            if !posix_paths {
                for arg in args.iter_mut().skip(1) {
                    *arg = path::arg_to_native(arg).into_owned();
                }
            }
            Ok(program(false, args))
        }
        Some(metadata::ExecutableKind::Batch) => {
            let mut args = argv;
            for arg in args.iter_mut().skip(1) {
                // Batch files treat a forward slash as the start of an option.
                let native = path::arg_to_native(arg);
                if native != *arg {
                    *arg = native.replace('/', "\\");
                }
            }
            Ok(program(true, args))
        }
        Some(metadata::ExecutableKind::Script(line)) if depth < 4 => {
            let (interpreter, rest) = match line.split_once([' ', '\t']) {
                Some((interpreter, rest)) => (interpreter, rest.trim()),
                None => (line.as_str(), ""),
            };
            let mut new_argv: Vec<String> = vec![];
            let mut interpreter = interpreter.to_owned();
            if interpreter.ends_with("/env") {
                let mut words = rest.split_whitespace().filter(|w| *w != "-S");
                words.next().ok_or(ENOENT)?.clone_into(&mut interpreter);
                new_argv.extend(words.map(str::to_owned));
            } else if !rest.is_empty() {
                new_argv.push(rest.to_owned());
            }
            // Use the interpreter from $PATH if the Unix path does not exist.
            if metadata::stat_path(&interpreter, true).is_err() {
                let name = interpreter.rsplit('/').next().unwrap();
                interpreter = match look_up(name, env) {
                    Some(found) => found,
                    None if name == "fish" => ours.ok_or(ENOENT)?.to_string_lossy().into_owned(),
                    None => return Err(ENOENT),
                };
            }
            new_argv.insert(0, interpreter.clone());
            new_argv.push(posix_path.to_owned());
            new_argv.extend(argv.into_iter().skip(1));
            resolve_program(&interpreter, new_argv, env, depth + 1)
        }
        _ => Err(ENOEXEC),
    }
}

/// Quote an argument such that the UCRT (and CommandLineToArgvW) parses it correctly.
fn append_quoted(line: &mut String, arg: &str, special: &[char]) {
    if !arg.is_empty() && !arg.contains(special) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '"' {
            line.extend(std::iter::repeat_n('\\', backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        line.push(c);
    }
    line.extend(std::iter::repeat_n('\\', backslashes));
    line.push('"');
}

/// Quote an argument for a batch file, following what Rust's standard library does: a quote is
/// doubled, and the expansion of variables is prevented by a substring expansion that is empty.
fn append_batch_quoted(line: &mut String, arg: &str) -> Result<(), c_int> {
    if arg.contains(['\r', '\n', '\0']) {
        return Err(EINVAL);
    }
    let plain = |c: char| c.is_alphanumeric() || r"#$*+-./:?@\_".contains(c);
    let quote = arg.is_empty() || arg.ends_with('\\') || !arg.chars().all(plain);
    if quote {
        line.push('"');
    }
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push('"');
            }
            '%' => line.push_str("%%cd:~,"),
            _ => {}
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        line.push(c);
    }
    if quote {
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
    Ok(())
}

fn command_line(program: &Program) -> Result<(String, String), c_int> {
    let mut line = String::new();
    if !program.is_batch {
        const SPACE: [char; 5] = [' ', '\t', '\n', '\x0b', '"'];
        // MSYS and MinGW programs expand these again unless they are quoted.
        const GLOB: [char; 13] = [
            ' ', '\t', '\n', '\x0b', '"', '*', '?', '[', '{', '~', '\'', '`', '@',
        ];
        // cmd.exe makes quotes part of the argument.
        let is_cmd = program.exe.to_ascii_lowercase().ends_with(r"\cmd.exe");
        let special: &[char] = if is_cmd { &SPACE } else { &GLOB };
        for (i, arg) in program.args.iter().enumerate() {
            if i != 0 {
                line.push(' ');
            }
            append_quoted(&mut line, arg, special);
        }
        return Ok((program.exe.clone(), line));
    }
    if program.exe.contains(['"', '%']) {
        return Err(EINVAL);
    }
    line.push_str("cmd.exe /e:ON /v:OFF /d /c \"\"");
    line.push_str(&program.exe);
    line.push('"');
    for arg in program.args.iter().skip(1) {
        line.push(' ');
        append_batch_quoted(&mut line, arg)?;
    }
    line.push('"');
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    Ok((system_root + r"\System32\cmd.exe", line))
}

fn environment_block(env: &[String], posix_paths: bool) -> Vec<u16> {
    let mut block = vec![];
    for entry in env {
        if let Some((name, value)) = entry.split_once('=') {
            // The process needs a native PATH in order to start.
            let value = if posix_paths && name != "PATH" {
                value.into()
            } else {
                path::env_to_native(name, value)
            };
            block.extend(path::wide(&format!("{name}={value}")));
        }
    }
    if env_value(env, "SystemRoot").is_none() && env_value(env, "SYSTEMROOT").is_none() {
        // Many system libraries do not load without this.
        if let Ok(root) = std::env::var("SystemRoot") {
            block.extend(path::wide(&format!("SystemRoot={root}")));
        }
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Closes the handles when dropped.
#[derive(Default)]
struct Handles(Vec<HANDLE>);

impl Drop for Handles {
    fn drop(&mut self) {
        for h in &self.0 {
            unsafe { CloseHandle(*h) };
        }
    }
}

fn spawn(
    posix_path: &str,
    argv: Vec<String>,
    env: Vec<String>,
    actions: &[FileAction],
    pgid: Option<pid_t>,
    ignore_sigint: bool,
) -> Result<pid_t, c_int> {
    fd::init();
    let last_error = || errno::last_win32();
    let program = resolve_program(posix_path, argv, &env, 0)?;
    let (exe, line) = command_line(&program)?;

    // Compute the fd table of the child: what it inherits, followed by the actions.
    let mut fds: Vec<Option<HANDLE>> = vec![];
    for fd in 0..32 {
        let inherited = fd < 3 || unsafe { fd::fcntl(fd, F_GETFD, 0) } == 0;
        fds.push(if inherited { fd::handle(fd) } else { None });
    }
    for action in actions {
        match *action {
            FileAction::Close(fd) => {
                if let Some(slot) = fds.get_mut(fd as usize) {
                    *slot = None;
                }
            }
            FileAction::Dup2(src, dst) => {
                // Sources are fds of ours, unless an earlier action has replaced them.
                let src = match fds.get(src as usize) {
                    Some(Some(h)) => *h,
                    _ => fd::handle(src).ok_or(EBADF)?,
                };
                let dst = usize::try_from(dst).map_err(|_| EBADF)?;
                if dst >= fds.len() {
                    fds.resize(dst + 1, None);
                }
                fds[dst] = Some(src);
            }
        }
    }
    while fds.len() > 3 && fds.last() == Some(&None) {
        fds.pop();
    }

    // The child must inherit these handles and no others.
    let mut handles = Handles::default();
    let mut child_fds = vec![INVALID_HANDLE_VALUE; fds.len()];
    for (slot, h) in child_fds.iter_mut().zip(&fds) {
        if let Some(h) = h {
            let h = fd::duplicate_handle(*h, true).ok_or_else(errno::get)?;
            handles.0.push(h);
            *slot = h;
        }
    }

    // This is how the UCRT passes fds to its children: their number, flags and handles.
    const FOPEN: u8 = 0x01;
    const FPIPE: u8 = 0x08;
    const FDEV: u8 = 0x40;
    let mut crt_fds: Vec<u8> = (child_fds.len() as u32).to_ne_bytes().to_vec();
    crt_fds.extend(child_fds.iter().map(|h| {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_TYPE_CHAR, FILE_TYPE_PIPE, GetFileType,
        };
        if *h == INVALID_HANDLE_VALUE {
            return 0;
        }
        match unsafe { GetFileType(*h) } {
            FILE_TYPE_CHAR => FOPEN | FDEV,
            FILE_TYPE_PIPE => FOPEN | FPIPE,
            _ => FOPEN,
        }
    }));
    for h in &child_fds {
        crt_fds.extend((*h as usize).to_ne_bytes());
    }

    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut attributes = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = attributes.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
            return Err(last_error());
        }
        if !handles.0.is_empty()
            && UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.0.as_ptr().cast(),
                size_of_val(handles.0.as_slice()),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
        {
            return Err(last_error());
        }

        let mut startup: STARTUPINFOEXW = std::mem::zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = child_fds[0];
        startup.StartupInfo.hStdOutput = child_fds[1];
        startup.StartupInfo.hStdError = child_fds[2];
        startup.StartupInfo.cbReserved2 = crt_fds.len() as u16;
        startup.StartupInfo.lpReserved2 = crt_fds.as_mut_ptr();
        startup.lpAttributeList = list;

        let mut flags =
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
        if ignore_sigint {
            // This makes the child ignore ctrl-c.
            flags |= CREATE_NEW_PROCESS_GROUP;
        }
        let mut info: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            path::wide(&exe).as_ptr(),
            path::wide(&line).as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            flags,
            environment_block(&env, program.posix_paths).as_ptr().cast(),
            std::ptr::null(),
            &startup.StartupInfo,
            &mut info,
        );
        let err = last_error();
        DeleteProcThreadAttributeList(list);
        if ok == 0 {
            return Err(err);
        }

        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        );
        AssignProcessToJobObject(job, info.hProcess);

        let pid = info.dwProcessId as pid_t;
        let mut children = CHILDREN.lock().unwrap();
        let mut wait = std::ptr::null_mut();
        RegisterWaitForSingleObject(
            &mut wait,
            info.hProcess,
            Some(on_child_exit),
            std::ptr::null(),
            INFINITE,
            WT_EXECUTEONLYONCE,
        );
        children.insert(
            pid,
            Child {
                process: info.hProcess as usize,
                job: job as usize,
                wait: wait as usize,
                pgid: match pgid {
                    None => own_pid(),
                    Some(0) => pid,
                    Some(pgid) => pgid,
                },
                killed_by: None,
            },
        );
        drop(children);
        ResumeThread(info.hThread);
        CloseHandle(info.hThread);
        Ok(pid)
    }
}

unsafe extern "system" fn on_child_exit(_context: *mut core::ffi::c_void, _timed_out: bool) {
    signals::deliver(SIGCHLD);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quoting() {
        let quoted = |arg| {
            let mut line = String::new();
            append_quoted(&mut line, arg, &[' ', '"', '*']);
            line
        };
        assert_eq!(quoted("plain"), "plain");
        assert_eq!(quoted(""), r#""""#);
        assert_eq!(quoted("a b"), r#""a b""#);
        assert_eq!(quoted("a*"), r#""a*""#);
        assert_eq!(quoted(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quoted(r"a b\"), r#""a b\\""#);
        assert_eq!(quoted(r#"\"x"#), r#""\\\"x""#);
    }

    #[test]
    fn test_batch_quoting() {
        let quoted = |arg| {
            let mut line = String::new();
            append_batch_quoted(&mut line, arg).map(|()| line)
        };
        assert_eq!(quoted("plain").unwrap(), "plain");
        assert_eq!(quoted("a&b").unwrap(), r#""a&b""#);
        assert_eq!(quoted("%PATH%").unwrap(), r#""%%cd:~,%PATH%%cd:~,%""#);
        assert!(quoted("a\nb").is_err());
    }

    #[test]
    fn test_wait_status() {
        assert!(WIFEXITED(wait_status(3)) && WEXITSTATUS(wait_status(3)) == 3);
        assert_eq!(WEXITSTATUS(wait_status(256)), 1);
        let status = wait_status(STATUS_CONTROL_C_EXIT);
        assert!(WIFSIGNALED(status) && WTERMSIG(status) == SIGINT);
    }
}
