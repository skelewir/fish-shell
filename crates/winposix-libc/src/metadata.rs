//! File metadata.
use crate::{errno, fd, path, *};
use std::{ffi::CStr, fs::File, io::Read as _};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};

const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct stat {
    pub st_dev: dev_t,
    pub st_ino: ino_t,
    pub st_mode: mode_t,
    pub st_nlink: u64,
    pub st_uid: uid_t,
    pub st_gid: gid_t,
    pub st_size: off_t,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
}

impl stat {
    pub fn is_executable_file(&self) -> bool {
        self.st_mode & S_IFMT == S_IFREG && self.st_mode & 0o100 != 0
    }
}

pub enum ExecutableKind {
    Binary,
    Batch,
    /// The shebang line without the "#!".
    Script(String),
}

/// Determine how to execute a file, given its native path.
pub fn executable_kind(native: &str) -> Option<ExecutableKind> {
    let name = native.rsplit('\\').next().unwrap_or(native);
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("exe" | "com") => return Some(ExecutableKind::Binary),
        Some("bat" | "cmd") => return Some(ExecutableKind::Batch),
        // Skip reading files that are unlikely to be executable.
        Some("dll" | "txt" | "json" | "md" | "html" | "png") => return None,
        _ => {}
    }
    let mut start = [0; 256];
    let len = File::open(native).ok()?.read(&mut start).ok()?;
    let start = &start[..len];
    if start.starts_with(b"MZ") {
        return Some(ExecutableKind::Binary);
    }
    let line = start.strip_prefix(b"#!")?.split(|b| *b == b'\n').next()?;
    Some(ExecutableKind::Script(
        String::from_utf8_lossy(line).trim().to_owned(),
    ))
}

const EXECUTABLE_EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];

/// `foo` can be used as a name for `foo.exe`. This returns the actual file.
pub fn find_executable(native: &str) -> String {
    let attributes =
        |path: &str| unsafe { GetFileAttributesW(path::native_to_wide(path).as_ptr()) };
    let name = native.rsplit('\\').next().unwrap_or(native);
    if name.is_empty() || name == "." || name == ".." {
        return native.to_owned();
    }
    let own = attributes(native);
    let is_dir = own != INVALID_FILE_ATTRIBUTES && own & FILE_ATTRIBUTE_DIRECTORY != 0;
    let has_ext = name.rsplit_once('.').is_some_and(|(_, ext)| {
        EXECUTABLE_EXTENSIONS
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    });
    if is_dir || has_ext {
        return native.to_owned();
    }
    // Prefer `npm.cmd` to the shell script `npm` next to it.
    EXECUTABLE_EXTENSIONS
        .iter()
        .map(|ext| format!("{native}.{ext}"))
        .find(|candidate| {
            let attributes = attributes(candidate);
            attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY == 0
        })
        .unwrap_or_else(|| native.to_owned())
}

fn timestamp(t: FILETIME) -> (i64, i64) {
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
    let ticks = (i64::from(t.dwHighDateTime) << 32 | i64::from(t.dwLowDateTime)) - UNIX_EPOCH;
    (
        ticks.div_euclid(10_000_000),
        ticks.rem_euclid(10_000_000) * 100,
    )
}

fn stat_handle(h: HANDLE) -> Result<stat, ()> {
    let mut st = stat {
        st_nlink: 1,
        st_uid: getuid(),
        st_gid: getuid(),
        ..Default::default()
    };
    match unsafe { GetFileType(h) } {
        FILE_TYPE_CHAR => {
            st.st_mode = S_IFCHR | 0o666;
            return Ok(st);
        }
        FILE_TYPE_PIPE => {
            st.st_mode = S_IFIFO | 0o600;
            return Ok(st);
        }
        _ => {}
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(h, &mut info) } == 0 {
        errno::fail_win32();
        return Err(());
    }
    st.st_dev = info.dwVolumeSerialNumber.into();
    st.st_ino = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    st.st_nlink = info.nNumberOfLinks.into();
    st.st_size = i64::from(info.nFileSizeHigh) << 32 | i64::from(info.nFileSizeLow);
    (st.st_atime, st.st_atime_nsec) = timestamp(info.ftLastAccessTime);
    (st.st_mtime, st.st_mtime_nsec) = timestamp(info.ftLastWriteTime);
    (st.st_ctime, st.st_ctime_nsec) = timestamp(info.ftLastWriteTime);
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let size = size_of_val(&basic) as u32;
    if unsafe { GetFileInformationByHandleEx(h, FileBasicInfo, (&raw mut basic).cast(), size) } != 0
    {
        (st.st_ctime, st.st_ctime_nsec) = timestamp(FILETIME {
            dwHighDateTime: (basic.ChangeTime >> 32) as u32,
            dwLowDateTime: basic.ChangeTime as u32,
        });
    }

    let mut tag: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        let size = size_of_val(&tag) as u32;
        unsafe {
            GetFileInformationByHandleEx(h, FileAttributeTagInfo, (&raw mut tag).cast(), size)
        };
    }
    st.st_mode = if is_link_tag(tag.ReparseTag) {
        S_IFLNK | 0o777
    } else if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        S_IFDIR | 0o755
    } else if info.dwFileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
        S_IFREG | 0o444
    } else {
        S_IFREG | 0o644
    };
    Ok(st)
}

pub(crate) fn is_link_tag(tag: u32) -> bool {
    matches!(tag, IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
}

pub fn stat_fd(fd: c_int) -> Result<stat, ()> {
    stat_handle(fd::handle(fd).ok_or(())?)
}

/// Sets errno on failure.
pub fn stat_path(posix_path: &str, follow: bool) -> Result<stat, ()> {
    if posix_path.is_empty() {
        errno::set(ENOENT);
        return Err(());
    }
    let native = path::to_native(posix_path);
    if native == "NUL" || posix_path == "/dev/tty" {
        return Ok(stat {
            st_mode: S_IFCHR | 0o666,
            st_nlink: 1,
            ..Default::default()
        });
    }
    let found = if native.ends_with('\\') {
        native
    } else {
        let own = path::native_to_wide(&native);
        if unsafe { GetFileAttributesW(own.as_ptr()) } == INVALID_FILE_ATTRIBUTES {
            find_executable(&native)
        } else {
            native
        }
    };
    let wide = path::native_to_wide(&found);
    let open = |flags| unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | flags,
            std::ptr::null_mut(),
        )
    };
    let mut h = open(if follow {
        0
    } else {
        FILE_FLAG_OPEN_REPARSE_POINT
    });
    // The stubs in WindowsApps can be executed but not opened.
    let is_stub = h == INVALID_HANDLE_VALUE
        && matches!(
            unsafe { GetLastError() },
            ERROR_CANT_ACCESS_FILE | ERROR_REPARSE_TAG_INVALID
        );
    if is_stub {
        h = open(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    if h == INVALID_HANDLE_VALUE {
        errno::fail_win32();
        return Err(());
    }
    let res = stat_handle(h);
    unsafe { CloseHandle(h) };
    let mut st = res?;
    if st.st_mode & S_IFMT == S_IFREG && executable_kind(&found).is_some() {
        st.st_mode |= 0o111;
    }
    Ok(st)
}

/// Only the write permission of the owner is supported.
pub unsafe fn chmod(path: *const c_char, mode: mode_t) -> c_int {
    let path = unsafe { CStr::from_ptr(path) };
    let wide = path::to_wide(&path::cstr(path));
    let old = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if old == INVALID_FILE_ATTRIBUTES {
        return errno::fail_win32();
    }
    // The attribute has a different meaning for directories.
    if old & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return 0;
    }
    let new = if mode & 0o200 == 0 {
        old | FILE_ATTRIBUTE_READONLY
    } else {
        old & !FILE_ATTRIBUTE_READONLY
    };
    if new != old && unsafe { SetFileAttributesW(wide.as_ptr(), new) } == 0 {
        return errno::fail_win32();
    }
    0
}
