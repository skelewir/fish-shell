//! opendir() and friends.
use crate::{errno, fd, metadata, path, *};
use std::ffi::CStr;
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};

#[repr(C)]
pub struct dirent {
    pub d_ino: ino_t,
    pub d_type: u8,
    pub d_name: [c_char; 1024],
}

pub struct DIR {
    fd: c_int,
    /// Inode, type and name.
    entries: Vec<(ino_t, u8, String)>,
    pos: usize,
    current: dirent,
}

pub unsafe fn opendir(path: *const c_char) -> *mut DIR {
    let path = path::cstr(unsafe { CStr::from_ptr(path) });
    let fd = fd::open_path(&path, O_RDONLY | O_DIRECTORY);
    if fd < 0 {
        return std::ptr::null_mut();
    }
    let entries = if path::is_root(&path) {
        drives()
    } else {
        match read_entries(fd::handle(fd).unwrap()) {
            Ok(entries) => entries,
            Err(err) => {
                unsafe { fd::close(fd) };
                errno::set(err);
                return std::ptr::null_mut();
            }
        }
    };
    Box::into_raw(Box::new(DIR {
        fd,
        entries,
        pos: 0,
        current: unsafe { std::mem::zeroed() },
    }))
}

fn drives() -> Vec<(ino_t, u8, String)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (0, DT_DIR, char::from(b'a' + i).to_string()))
        .collect()
}

fn read_entries(h: HANDLE) -> Result<Vec<(ino_t, u8, String)>, c_int> {
    let mut entries = vec![];
    // u64 for the alignment.
    let mut buf = vec![0u64; 8192];
    loop {
        let ok = unsafe {
            GetFileInformationByHandleEx(
                h,
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                size_of_val(buf.as_slice()) as u32,
            )
        };
        if ok == 0 {
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_FILES => Ok(entries),
                err => Err(errno::from_win32(err)),
            };
        }
        let mut ptr: *const u8 = buf.as_ptr().cast();
        loop {
            let info: *const FILE_ID_BOTH_DIR_INFO = ptr.cast();
            let (name, attributes, tag, id, next) = unsafe {
                let name = std::slice::from_raw_parts(
                    (&raw const (*info).FileName).cast::<u16>(),
                    (*info).FileNameLength as usize / 2,
                );
                (
                    String::from_utf16_lossy(name),
                    (*info).FileAttributes,
                    (*info).EaSize,
                    (*info).FileId,
                    (*info).NextEntryOffset,
                )
            };
            // For reparse points, EaSize contains the tag.
            let d_type =
                if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && metadata::is_link_tag(tag) {
                    DT_LNK
                } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    DT_DIR
                } else {
                    DT_REG
                };
            entries.push((id as ino_t, d_type, name));
            if next == 0 {
                break;
            }
            ptr = unsafe { ptr.add(next as usize) };
        }
    }
}

pub unsafe fn readdir(dir: *mut DIR) -> *mut dirent {
    let dir = unsafe { &mut *dir };
    let Some((ino, d_type, name)) = dir.entries.get(dir.pos) else {
        return std::ptr::null_mut();
    };
    dir.pos += 1;
    dir.current.d_ino = *ino;
    dir.current.d_type = *d_type;
    let len = name.len().min(dir.current.d_name.len() - 1);
    for (dst, src) in dir.current.d_name.iter_mut().zip(&name.as_bytes()[..len]) {
        *dst = *src as c_char;
    }
    dir.current.d_name[len] = 0;
    &mut dir.current
}

pub unsafe fn rewinddir(dir: *mut DIR) {
    unsafe { (*dir).pos = 0 };
}

pub unsafe fn dirfd(dir: *mut DIR) -> c_int {
    unsafe { (*dir).fd }
}

pub unsafe fn closedir(dir: *mut DIR) -> c_int {
    let dir = unsafe { Box::from_raw(dir) };
    unsafe { fd::close(dir.fd) }
}

/// The path of an open directory or file, in fish's form.
pub fn path_of_fd(fd: c_int) -> Result<String, c_int> {
    let h = fd::handle(fd).ok_or(EBADF)?;
    if fd::with_info(fd, |info| info.is_root) {
        return Ok("/".to_owned());
    }
    let mut buf = vec![0u16; 32768];
    let len = unsafe { GetFinalPathNameByHandleW(h, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if len == 0 || len as usize >= buf.len() {
        return Err(errno::last_win32());
    }
    Ok(path::from_native_wide(&buf[..len as usize]))
}
