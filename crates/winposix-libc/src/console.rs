//! Terminal emulation on top of the Windows console.
//!
//! The console is switched to virtual terminal sequences, so fish's own terminal code works as it
//! is. `termios` is mapped to the console mode:
//!
//! | termios | console input mode        |
//! |---------|---------------------------|
//! | ICANON  | ENABLE_LINE_INPUT         |
//! | ECHO    | ENABLE_ECHO_INPUT         |
//! | ISIG    | ENABLE_PROCESSED_INPUT    |
//! | !ICANON | ENABLE_VIRTUAL_TERMINAL_INPUT and ENABLE_WINDOW_INPUT |
use crate::{errno, fd, path, signals, *};
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock, atomic::Ordering},
    time::Duration,
};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::Console::*};

const CP_UTF8: u32 = 65001;

/// The console which belongs to the process, regardless of redirections.
struct Console {
    input: usize,
    output: usize,
    original_output_mode: CONSOLE_MODE,
    original_codepages: (u32, u32),
}

static CONSOLE: OnceLock<Option<Console>> = OnceLock::new();

fn console() -> Option<&'static Console> {
    CONSOLE
        .get_or_init(|| {
            let open = |name| unsafe {
                CreateFileW(
                    path::wide(name).as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            let (input, output) = (open("CONIN$"), open("CONOUT$"));
            if input == INVALID_HANDLE_VALUE || output == INVALID_HANDLE_VALUE {
                return None;
            }
            Some(Console {
                input: input as usize,
                output: output as usize,
                original_output_mode: get_mode(output)?,
                original_codepages: unsafe { (GetConsoleCP(), GetConsoleOutputCP()) },
            })
        })
        .as_ref()
}

pub(crate) fn init() {
    extern "C" fn at_exit() {
        restore();
    }
    if console().is_none() {
        return;
    }
    unsafe {
        SetConsoleCP(CP_UTF8);
        SetConsoleOutputCP(CP_UTF8);
        crate::atexit(at_exit);
    }
    enable_vt_output();
}

/// Undo what init() did, for the benefit of the program that started us.
pub(crate) fn restore() {
    let Some(Some(con)) = CONSOLE.get() else {
        return;
    };
    unsafe {
        SetConsoleMode(con.output as HANDLE, con.original_output_mode);
        SetConsoleCP(con.original_codepages.0);
        SetConsoleOutputCP(con.original_codepages.1);
    }
}

/// External programs can turn this off.
fn enable_vt_output() {
    if let Some(con) = console() {
        let out = con.output as HANDLE;
        if let Some(mode) = get_mode(out) {
            unsafe {
                SetConsoleMode(
                    out,
                    mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                )
            };
        }
    }
}

fn get_mode(h: HANDLE) -> Option<CONSOLE_MODE> {
    let mut mode = 0;
    (unsafe { GetConsoleMode(h, &mut mode) } != 0).then_some(mode)
}

pub(crate) fn is_console(h: HANDLE) -> bool {
    get_mode(h).is_some()
}

/// UTF-8 input that was received from the console but not yet read by fish.
struct Input {
    bytes: VecDeque<u8>,
    high_surrogate: Option<u16>,
}

static INPUT: Mutex<Input> = Mutex::new(Input {
    bytes: VecDeque::new(),
    high_surrogate: None,
});

impl Input {
    fn push_utf16(&mut self, unit: u16) {
        let units: Vec<u16> = self
            .high_surrogate
            .take()
            .into_iter()
            .chain([unit])
            .collect();
        if (0xD800..0xDC00).contains(&unit) {
            self.high_surrogate = Some(unit);
            return;
        }
        self.bytes.extend(String::from_utf16_lossy(&units).bytes());
    }

    /// Process all pending console events without blocking.
    fn fill(&mut self, h: HANDLE) {
        loop {
            let mut count = 0;
            if unsafe { GetNumberOfConsoleInputEvents(h, &mut count) } == 0 || count == 0 {
                return;
            }
            let mut records: [INPUT_RECORD; 128] = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                ReadConsoleInputW(h, records.as_mut_ptr(), records.len() as u32, &mut count)
            };
            if ok == 0 {
                return;
            }
            for record in &records[..count as usize] {
                match u32::from(record.EventType) {
                    KEY_EVENT => {
                        let key = unsafe { record.Event.KeyEvent };
                        if let Some(unit) = key_to_utf16(&key) {
                            for _ in 0..key.wRepeatCount.max(1) {
                                self.push_utf16(unit);
                            }
                        }
                    }
                    WINDOW_BUFFER_SIZE_EVENT => signals::deliver(SIGWINCH),
                    _ => {}
                }
            }
        }
    }
}

fn key_to_utf16(key: &KEY_EVENT_RECORD) -> Option<u16> {
    const VK_SPACE: u16 = 0x20;
    const VK_MENU: u16 = 0x12;
    const VK_2: u16 = 0x32;
    let unit = unsafe { key.uChar.UnicodeChar };
    if key.bKeyDown == 0 {
        // Characters entered as Alt+Numpad arrive when Alt is released.
        return (key.wVirtualKeyCode == VK_MENU && unit != 0).then_some(unit);
    }
    let ctrl = key.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
    // ctrl-space is NUL, while other keys without a character are modifiers.
    (unit != 0 || ctrl && matches!(key.wVirtualKeyCode, VK_SPACE | VK_2)).then_some(unit)
}

fn is_canonical(h: HANDLE) -> bool {
    get_mode(h).is_some_and(|mode| mode & ENABLE_LINE_INPUT != 0)
}

pub(crate) fn is_readable(h: HANDLE) -> bool {
    let mut input = INPUT.lock().unwrap();
    if !input.bytes.is_empty() {
        return true;
    }
    if !is_canonical(h) {
        input.fill(h);
        return !input.bytes.is_empty();
    }
    // Leave the events to ReadConsoleW(), but remove anything it would ignore.
    loop {
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut count = 0;
        if unsafe { PeekConsoleInputW(h, &mut record, 1, &mut count) } == 0 || count == 0 {
            return false;
        }
        if u32::from(record.EventType) == KEY_EVENT
            && key_to_utf16(unsafe { &record.Event.KeyEvent }).is_some()
        {
            return true;
        }
        unsafe { ReadConsoleInputW(h, &mut record, 1, &mut count) };
    }
}

pub(crate) fn read(h: HANDLE, buf: &mut [u8], nonblocking: bool) -> c_int {
    let signals_before = signals::DELIVERED.load(Ordering::SeqCst);
    loop {
        if is_readable(h) || is_canonical(h) && !nonblocking {
            let mut input = INPUT.lock().unwrap();
            if input.bytes.is_empty() {
                drop(input);
                let mut line = [0u16; 4096];
                let mut len = 0;
                let ok = unsafe {
                    ReadConsoleW(
                        h,
                        line.as_mut_ptr().cast(),
                        line.len() as u32,
                        &mut len,
                        std::ptr::null(),
                    )
                };
                if ok == 0 {
                    return errno::fail_win32();
                }
                if len == 0 && unsafe { GetLastError() } == ERROR_OPERATION_ABORTED {
                    return errno::fail(EINTR);
                }
                let line = String::from_utf16_lossy(&line[..len as usize]).replace("\r\n", "\n");
                // ctrl-z is how to enter EOF.
                if line.is_empty() || line.starts_with('\x1a') {
                    return 0;
                }
                input = INPUT.lock().unwrap();
                input.bytes.extend(line.bytes());
            }
            let len = buf.len().min(input.bytes.len());
            for (dst, src) in buf.iter_mut().zip(input.bytes.drain(..len)) {
                *dst = src;
            }
            return len as c_int;
        }
        if nonblocking {
            return errno::fail(EAGAIN);
        }
        if signals::is_main_thread() && signals::DELIVERED.load(Ordering::SeqCst) != signals_before
        {
            return errno::fail(EINTR);
        }
        // Wake up now and then to look for signals.
        fd::wait_any(&[h], Some(Duration::from_millis(50)));
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct termios {
    pub c_iflag: c_uint,
    pub c_oflag: c_uint,
    pub c_cflag: c_uint,
    pub c_lflag: c_uint,
    pub c_cc: [u8; NCCS],
}

/// The last termios that was set, with the console mode that resulted from it.
static CURRENT: Mutex<Option<(termios, CONSOLE_MODE)>> = Mutex::new(None);

fn termios_from_mode(mode: CONSOLE_MODE) -> termios {
    let mut c_cc = [_POSIX_VDISABLE; NCCS];
    c_cc[VINTR] = 3;
    c_cc[VQUIT] = 28;
    c_cc[VERASE] = 127;
    c_cc[VKILL] = 21;
    c_cc[VEOF] = 4;
    c_cc[VMIN] = 1;
    c_cc[VSTART] = 17;
    c_cc[VSTOP] = 19;
    c_cc[VSUSP] = 26;
    let flag = |console, flags| if mode & console != 0 { flags } else { 0 };
    termios {
        c_iflag: ICRNL,
        c_oflag: OPOST | ONLCR,
        c_cflag: CS8,
        c_lflag: IEXTEN
            | flag(ENABLE_LINE_INPUT, ICANON)
            | flag(ENABLE_ECHO_INPUT, ECHO | ECHOE)
            | flag(ENABLE_PROCESSED_INPUT, ISIG),
        c_cc,
    }
}

fn console_for(fd: c_int) -> Option<HANDLE> {
    if !is_console(fd::handle(fd)?) {
        errno::set(ENOTTY);
        return None;
    }
    let Some(con) = console() else {
        errno::set(ENOTTY);
        return None;
    };
    Some(con.input as HANDLE)
}

pub unsafe fn tcgetattr(fd: c_int, tio: *mut termios) -> c_int {
    let Some(h) = console_for(fd) else { return -1 };
    let Some(mode) = get_mode(h) else {
        return errno::fail_win32();
    };
    let res = match *CURRENT.lock().unwrap() {
        Some((tio, set_mode)) if set_mode == mode => tio,
        _ => termios_from_mode(mode),
    };
    unsafe { tio.write(res) };
    0
}

pub unsafe fn tcsetattr(fd: c_int, _when: c_int, tio: *const termios) -> c_int {
    let Some(h) = console_for(fd) else { return -1 };
    let Some(mut mode) = get_mode(h) else {
        return errno::fail_win32();
    };
    let tio = unsafe { *tio };
    // Our parent may have started us with ctrl-c disabled, but whoever controls the terminal needs it.
    unsafe { SetConsoleCtrlHandler(None, 0) };
    let mut set = |flag: CONSOLE_MODE, on: bool| if on { mode |= flag } else { mode &= !flag };
    let canonical = tio.c_lflag & ICANON != 0;
    set(ENABLE_LINE_INPUT, canonical);
    set(ENABLE_ECHO_INPUT, canonical && tio.c_lflag & ECHO != 0);
    set(ENABLE_PROCESSED_INPUT, tio.c_lflag & ISIG != 0);
    set(ENABLE_VIRTUAL_TERMINAL_INPUT, !canonical);
    set(ENABLE_WINDOW_INPUT, !canonical);
    if unsafe { SetConsoleMode(h, mode) } == 0 {
        return errno::fail_win32();
    }
    *CURRENT.lock().unwrap() = Some((tio, get_mode(h).unwrap_or(mode)));
    enable_vt_output();
    0
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct winsize {
    pub ws_row: c_ushort,
    pub ws_col: c_ushort,
    pub ws_xpixel: c_ushort,
    pub ws_ypixel: c_ushort,
}

/// Only supports TIOCGWINSZ.
pub unsafe fn ioctl(fd: c_int, request: c_int, winsize: *mut winsize) -> c_int {
    if request != TIOCGWINSZ {
        return errno::fail(EINVAL);
    }
    if console_for(fd).is_none() {
        return -1;
    }
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    let out = console().unwrap().output as HANDLE;
    if unsafe { GetConsoleScreenBufferInfo(out, &mut info) } == 0 {
        return errno::fail_win32();
    }
    let window = info.srWindow;
    unsafe {
        winsize.write(crate::winsize {
            ws_row: (window.Bottom - window.Top + 1) as c_ushort,
            ws_col: (window.Right - window.Left + 1) as c_ushort,
            ws_xpixel: 0,
            ws_ypixel: 0,
        });
    }
    0
}
