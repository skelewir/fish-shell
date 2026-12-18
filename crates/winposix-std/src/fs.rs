//! `std::fs` on top of file descriptors.
use crate::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use fish_winposix_libc::{self as libc, errno, fd, metadata as stat, mode_t, path};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn native(path: impl AsRef<Path>) -> String {
    path::to_native(&path.as_ref().to_string_lossy())
}

fn check(res: i64) -> io::Result<i64> {
    if res < 0 { Err(last_error()) } else { Ok(res) }
}

/// The UCRT functions do not set the Win32 error.
fn last_error() -> io::Error {
    io::Error::from_raw_os_error(errno::to_win32(errno::get()) as i32)
}

#[derive(Debug)]
pub struct File(pub(crate) OwnedFd);

impl File {
    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new().read(true).open(path)
    }
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
    }
    pub fn create_new(path: impl AsRef<Path>) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
    }
    pub fn set_modified(&self, time: SystemTime) -> io::Result<()> {
        use std::os::windows::io::FromRawHandle as _;
        let handle = fd::handle(self.0.as_raw_fd()).ok_or(io::ErrorKind::InvalidInput)?;
        // Borrow the handle; the fd owns it.
        let file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
        file.set_modified(time)
    }
    pub fn metadata(&self) -> io::Result<Metadata> {
        stat::stat_fd(self.0.as_raw_fd())
            .map(Metadata)
            .map_err(|()| last_error())
    }
    /// The only permission that could change is the read-only attribute.
    pub fn set_permissions(&self, _permissions: Permissions) -> io::Result<()> {
        Ok(())
    }
    pub fn sync_all(&self) -> io::Result<()> {
        check(unsafe { sys::_commit(self.0.as_raw_fd()) }.into()).map(|_| ())
    }
    pub fn set_len(&self, len: u64) -> io::Result<()> {
        match unsafe { sys::_chsize_s(self.0.as_raw_fd(), len as i64) } {
            0 => Ok(()),
            err => Err(io::Error::from_raw_os_error(errno::to_win32(err) as i32)),
        }
    }
}

mod sys {
    unsafe extern "C" {
        pub fn _commit(fd: i32) -> i32;
        pub fn _chsize_s(fd: i32, size: i64) -> i32;
        pub fn _lseeki64(fd: i32, offset: i64, whence: i32) -> i64;
    }
}

impl Read for &File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        check(unsafe { libc::read(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } as i64)
            .map(|len| len as usize)
    }
}
impl Write for &File {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        check(unsafe { libc::write(self.0.as_raw_fd(), buf.as_ptr().cast(), buf.len()) } as i64)
            .map(|len| len as usize)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for &File {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let (offset, whence) = match pos {
            SeekFrom::Start(offset) => (offset as i64, 0),
            SeekFrom::Current(offset) => (offset, 1),
            SeekFrom::End(offset) => (offset, 2),
        };
        check(unsafe { sys::_lseeki64(self.0.as_raw_fd(), offset, whence) }).map(|pos| pos as u64)
    }
}
impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}
impl Write for File {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for File {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        (&*self).seek(pos)
    }
}

#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
    pub(crate) custom_flags: i32,
}

macro_rules! setters {
    ($($name:ident)*) => {
        $(pub fn $name(&mut self, $name: bool) -> &mut Self {
            self.$name = $name;
            self
        })*
    };
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }
    setters!(read write append truncate create create_new);
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        let mut flags = self.custom_flags
            | match (self.read, self.write || self.append) {
                (true, true) => libc::O_RDWR,
                (false, true) => libc::O_WRONLY,
                (true, false) => libc::O_RDONLY,
                (false, false) => return Err(io::ErrorKind::InvalidInput.into()),
            };
        for (on, flag) in [
            (self.append, libc::O_APPEND),
            (self.truncate, libc::O_TRUNC),
            (self.create, libc::O_CREAT),
            (self.create_new, libc::O_CREAT | libc::O_EXCL),
        ] {
            if on {
                flags |= flag;
            }
        }
        let fd = fd::open_path(&path.as_ref().to_string_lossy(), flags);
        check(fd.into())?;
        Ok(File(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Metadata(pub(crate) libc::stat);

impl Metadata {
    pub fn file_type(&self) -> FileType {
        FileType(self.0.st_mode & libc::S_IFMT)
    }
    pub fn is_dir(&self) -> bool {
        self.file_type().is_dir()
    }
    pub fn is_file(&self) -> bool {
        self.file_type().is_file()
    }
    pub fn is_symlink(&self) -> bool {
        self.file_type().is_symlink()
    }
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.0.st_size as u64
    }
    pub fn permissions(&self) -> Permissions {
        Permissions(self.0.st_mode & !libc::S_IFMT)
    }
    pub fn modified(&self) -> io::Result<SystemTime> {
        let secs = self.0.st_mtime;
        let base = if secs >= 0 {
            UNIX_EPOCH + Duration::from_secs(secs as u64)
        } else {
            UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs())
        };
        Ok(base + Duration::from_nanos(self.0.st_mtime_nsec as u64))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileType(mode_t);

impl FileType {
    pub(crate) fn is(&self, typ: mode_t) -> bool {
        self.0 == typ
    }
    pub fn is_dir(&self) -> bool {
        self.is(libc::S_IFDIR)
    }
    pub fn is_file(&self) -> bool {
        self.is(libc::S_IFREG)
    }
    pub fn is_symlink(&self) -> bool {
        self.is(libc::S_IFLNK)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permissions(pub(crate) u32);

impl Permissions {
    pub fn readonly(&self) -> bool {
        self.0 & 0o200 == 0
    }
    pub fn set_readonly(&mut self, readonly: bool) {
        if readonly {
            self.0 &= !0o222;
        } else {
            self.0 |= 0o200;
        }
    }
}

pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    stat::stat_path(&path.as_ref().to_string_lossy(), true)
        .map(Metadata)
        .map_err(|()| last_error())
}

pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    stat::stat_path(&path.as_ref().to_string_lossy(), false)
        .map(Metadata)
        .map_err(|()| last_error())
}

pub fn set_permissions(path: impl AsRef<Path>, permissions: Permissions) -> io::Result<()> {
    let path = native(path);
    let mut real = std::fs::metadata(&path)?.permissions();
    real.set_readonly(permissions.0 & 0o200 == 0);
    std::fs::set_permissions(path, real)
}

pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let res = std::fs::canonicalize(native(path))?;
    Ok(path::from_native(&res.to_string_lossy()).into())
}

pub fn read_link(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let res = std::fs::read_link(native(path))?;
    Ok(path::from_native(&res.to_string_lossy()).into())
}

pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::remove_file(native(path))
}

pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::remove_dir_all(native(path))
}

pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::create_dir_all(native(path))
}

pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::create_dir(native(path))
}

pub fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    std::fs::remove_dir(native(path))
}

pub struct DirEntry(std::fs::DirEntry);

impl DirEntry {
    pub fn file_name(&self) -> std::ffi::OsString {
        self.0.file_name()
    }
}

pub struct ReadDir(std::fs::ReadDir);

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;
    fn next(&mut self) -> Option<Self::Item> {
        Some(self.0.next()?.map(DirEntry))
    }
}

pub fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
    std::fs::read_dir(native(path)).map(ReadDir)
}

pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let (from, to) = (native(from), native(to));
    // Virus scanners and indexers like to open new files for a moment.
    for _ in 0..20 {
        match std::fs::rename(&from, &to) {
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(Duration::from_millis(5));
            }
            res => return res,
        }
    }
    std::fs::rename(from, to)
}

pub fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    std::fs::copy(native(from), native(to))
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let mut res = vec![];
    File::open(path)?.read_to_end(&mut res)?;
    Ok(res)
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let mut res = String::new();
    File::open(path)?.read_to_string(&mut res)?;
    Ok(res)
}

pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    File::create(path)?.write_all(contents.as_ref())
}

pub fn exists(path: impl AsRef<Path>) -> io::Result<bool> {
    match metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[derive(Debug, Default)]
pub struct DirBuilder {
    recursive: bool,
}

impl DirBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn recursive(&mut self, recursive: bool) -> &mut Self {
        self.recursive = recursive;
        self
    }
    pub fn create(&self, path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(self.recursive)
            .create(native(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_replace_open_file() {
        let dir = crate::env::temp_dir();
        let pid = std::process::id();
        let (a, b) = (
            dir.join(format!("fish-a{pid}")),
            dir.join(format!("fish-b{pid}")),
        );
        write(&a, "a").unwrap();
        write(&b, "b").unwrap();
        // fish replaces its history file while other instances have it open.
        let mut open = File::open(&b).unwrap();
        rename(&a, &b).unwrap();
        let mut old = String::new();
        open.read_to_string(&mut old).unwrap();
        assert_eq!(old, "b");
        assert_eq!(read_to_string(&b).unwrap(), "a");
        drop(open);
        remove_file(&b).unwrap();
        assert_eq!(metadata(&b).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn test_root_and_executables() {
        assert!(metadata("/").unwrap().is_dir());
        assert!(metadata("/c").unwrap().is_dir());
        // The extension can be omitted.
        let cmd = metadata("/c/Windows/System32/cmd").unwrap();
        assert!(cmd.is_file() && cmd.permissions().0 & 0o100 != 0);
    }
}
