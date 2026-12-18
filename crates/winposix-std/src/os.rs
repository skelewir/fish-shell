pub use std::os::*;

pub mod fd {
    use fish_winposix_libc as libc;
    use std::{marker::PhantomData, mem::ManuallyDrop};

    pub type RawFd = i32;

    pub trait AsRawFd {
        fn as_raw_fd(&self) -> RawFd;
    }
    pub trait FromRawFd {
        /// # Safety
        /// The fd must be open and owned by the caller.
        unsafe fn from_raw_fd(fd: RawFd) -> Self;
    }
    pub trait IntoRawFd {
        fn into_raw_fd(self) -> RawFd;
    }
    pub trait AsFd {
        fn as_fd(&self) -> BorrowedFd<'_>;
    }

    #[derive(Debug)]
    pub struct OwnedFd(RawFd);

    #[derive(Clone, Copy, Debug)]
    pub struct BorrowedFd<'fd>(RawFd, PhantomData<&'fd OwnedFd>);

    impl BorrowedFd<'_> {
        /// # Safety
        /// The fd must remain open.
        pub const unsafe fn borrow_raw(fd: RawFd) -> Self {
            Self(fd, PhantomData)
        }
    }

    impl Drop for OwnedFd {
        fn drop(&mut self) {
            unsafe { libc::close(self.0) };
        }
    }
    impl AsRawFd for RawFd {
        fn as_raw_fd(&self) -> RawFd {
            *self
        }
    }
    impl AsRawFd for OwnedFd {
        fn as_raw_fd(&self) -> RawFd {
            self.0
        }
    }
    impl AsRawFd for BorrowedFd<'_> {
        fn as_raw_fd(&self) -> RawFd {
            self.0
        }
    }
    impl<T: AsRawFd + ?Sized> AsRawFd for &T {
        fn as_raw_fd(&self) -> RawFd {
            (**self).as_raw_fd()
        }
    }
    impl FromRawFd for OwnedFd {
        unsafe fn from_raw_fd(fd: RawFd) -> Self {
            assert_ne!(fd, -1);
            Self(fd)
        }
    }
    impl IntoRawFd for OwnedFd {
        fn into_raw_fd(self) -> RawFd {
            ManuallyDrop::new(self).0
        }
    }
    impl AsFd for OwnedFd {
        fn as_fd(&self) -> BorrowedFd<'_> {
            BorrowedFd(self.0, PhantomData)
        }
    }
    impl AsFd for BorrowedFd<'_> {
        fn as_fd(&self) -> BorrowedFd<'_> {
            *self
        }
    }
    impl<T: AsFd + ?Sized> AsFd for &T {
        fn as_fd(&self) -> BorrowedFd<'_> {
            (**self).as_fd()
        }
    }
}

pub mod unix {
    pub mod io {
        pub use super::super::fd::*;
    }

    pub mod prelude {
        pub use super::{ffi::*, fs::*, io::*};
    }

    pub mod ffi {
        use std::ffi::{OsStr, OsString};

        /// The bytes of an OsStr are UTF-8, where unpaired surrogates are encoded like other code
        /// points. Anything else that fish may pass cannot be part of a Windows file name.
        pub trait OsStrExt {
            fn as_bytes(&self) -> &[u8];
            fn from_bytes(bytes: &[u8]) -> &Self;
        }

        impl OsStrExt for OsStr {
            fn as_bytes(&self) -> &[u8] {
                self.as_encoded_bytes()
            }
            fn from_bytes(bytes: &[u8]) -> &Self {
                match std::str::from_utf8(bytes) {
                    Ok(s) => OsStr::new(s),
                    // We can't return something borrowed here. This should be rare enough.
                    Err(_) => {
                        let s = String::from_utf8_lossy(bytes).into_owned();
                        OsStr::new(Box::leak(s.into_boxed_str()))
                    }
                }
            }
        }

        pub trait OsStringExt {
            fn from_vec(bytes: Vec<u8>) -> Self;
            fn into_vec(self) -> Vec<u8>;
        }

        impl OsStringExt for OsString {
            fn from_vec(bytes: Vec<u8>) -> Self {
                match String::from_utf8(bytes) {
                    Ok(s) => s.into(),
                    Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned().into(),
                }
            }
            fn into_vec(self) -> Vec<u8> {
                self.into_encoded_bytes()
            }
        }
    }

    pub mod fs {
        use crate::{
            fs::{DirBuilder, File, FileType, Metadata, OpenOptions, Permissions},
            os::fd::AsFd,
        };
        use fish_winposix_libc::{self as libc, path};
        use std::{io, path::Path};

        pub trait MetadataExt {
            fn dev(&self) -> u64;
            fn ino(&self) -> u64;
            fn mode(&self) -> u32;
            fn nlink(&self) -> u64;
            fn uid(&self) -> u32;
            fn gid(&self) -> u32;
            fn size(&self) -> u64;
            fn atime(&self) -> i64;
            fn atime_nsec(&self) -> i64;
            fn mtime(&self) -> i64;
            fn mtime_nsec(&self) -> i64;
            fn ctime(&self) -> i64;
            fn ctime_nsec(&self) -> i64;
        }
        macro_rules! getters {
            ($($name:ident $field:ident $typ:ty;)*) => {
                $(fn $name(&self) -> $typ { self.0.$field as $typ })*
            };
        }
        impl MetadataExt for Metadata {
            getters! {
                dev st_dev u64; ino st_ino u64; mode st_mode u32; nlink st_nlink u64;
                uid st_uid u32; gid st_gid u32; size st_size u64;
                atime st_atime i64; atime_nsec st_atime_nsec i64;
                mtime st_mtime i64; mtime_nsec st_mtime_nsec i64;
                ctime st_ctime i64; ctime_nsec st_ctime_nsec i64;
            }
        }

        pub trait FileTypeExt {
            fn is_block_device(&self) -> bool;
            fn is_char_device(&self) -> bool;
            fn is_fifo(&self) -> bool;
            fn is_socket(&self) -> bool;
        }
        impl FileTypeExt for FileType {
            fn is_block_device(&self) -> bool {
                self.is(libc::S_IFBLK)
            }
            fn is_char_device(&self) -> bool {
                self.is(libc::S_IFCHR)
            }
            fn is_fifo(&self) -> bool {
                self.is(libc::S_IFIFO)
            }
            fn is_socket(&self) -> bool {
                self.is(libc::S_IFSOCK)
            }
        }

        pub trait PermissionsExt {
            fn mode(&self) -> u32;
            fn from_mode(mode: u32) -> Self;
        }
        impl PermissionsExt for Permissions {
            fn mode(&self) -> u32 {
                self.0
            }
            fn from_mode(mode: u32) -> Self {
                Self(mode)
            }
        }

        pub trait OpenOptionsExt {
            fn mode(&mut self, mode: u32) -> &mut Self;
            fn custom_flags(&mut self, flags: i32) -> &mut Self;
        }
        impl OpenOptionsExt for OpenOptions {
            fn mode(&mut self, _mode: u32) -> &mut Self {
                self
            }
            fn custom_flags(&mut self, flags: i32) -> &mut Self {
                self.custom_flags = flags;
                self
            }
        }

        pub trait DirBuilderExt {
            fn mode(&mut self, mode: u32) -> &mut Self;
        }
        impl DirBuilderExt for DirBuilder {
            /// New directories inherit the access rights of their parent.
            fn mode(&mut self, _mode: u32) -> &mut Self {
                self
            }
        }

        pub fn fchown(_fd: impl AsFd, _uid: Option<u32>, _gid: Option<u32>) -> io::Result<()> {
            Ok(())
        }

        pub fn symlink(original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
            let original = path::to_native(&original.as_ref().to_string_lossy());
            let link = path::to_native(&link.as_ref().to_string_lossy());
            let target = Path::new(&link).parent().unwrap().join(&original);
            if target.is_dir() {
                std::os::windows::fs::symlink_dir(original, link)
            } else {
                std::os::windows::fs::symlink_file(original, link)
            }
        }

        // Let AsRawFd etc. be implemented next to the traits for fds.
        use crate::os::fd::{AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
        impl AsRawFd for File {
            fn as_raw_fd(&self) -> RawFd {
                self.0.as_raw_fd()
            }
        }
        impl AsFd for File {
            fn as_fd(&self) -> BorrowedFd<'_> {
                self.0.as_fd()
            }
        }
        impl FromRawFd for File {
            unsafe fn from_raw_fd(fd: RawFd) -> Self {
                Self(unsafe { OwnedFd::from_raw_fd(fd) })
            }
        }
        impl IntoRawFd for File {
            fn into_raw_fd(self) -> RawFd {
                self.0.into_raw_fd()
            }
        }
        impl From<OwnedFd> for File {
            fn from(fd: OwnedFd) -> Self {
                Self(fd)
            }
        }
        impl From<File> for OwnedFd {
            fn from(file: File) -> Self {
                file.0
            }
        }
    }
}
