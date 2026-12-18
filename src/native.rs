//! Conversion of text in native syntax to the form that fish uses internally.
//!
//! Variables, the output of other programs and users may supply paths like `C:\dir`. Strings keep
//! that form until fish itself uses them as a path; then they become `/c/dir`.
//! Outside of Windows, both forms are the same, and these functions change nothing.

use crate::{env::PATH_ARRAY_SEP, prelude::*};
use std::borrow::Cow;

/// Convert `C:\dir` and `/c/dir` to `C:/dir`, `/dir` to `C:/dir` on the current drive,
/// `\\server\share` to `//server/share`, and `a\b` to `a/b`.
pub fn path_from_native(path: &wstr) -> Cow<'_, wstr> {
    #[cfg(windows)]
    if path.contains('\\') || path.starts_with('/') || has_drive(path) {
        let mut res = WString::from_str(&libc::path::canonical(&path.to_string()));
        // This matters for completions.
        if (path.ends_with('/') || path.ends_with('\\')) && !res.ends_with('/') {
            res.push('/');
        }
        return Cow::Owned(res);
    }
    Cow::Borrowed(path)
}

/// The length of the root of an absolute path: `/` or, on Windows, `C:/`. 0 for other paths.
pub fn root_len(path: &wstr) -> usize {
    #[cfg(windows)]
    if has_drive(path) {
        return path.len().min(3);
    }
    usize::from(path.as_char_slice().first() == Some(&'/'))
}

pub fn is_absolute(path: &wstr) -> bool {
    root_len(path) > 0
}

/// Split `C:/dir` into `C:` and `/dir`. Without a drive, the first part is empty.
pub fn split_drive(path: &wstr) -> (&wstr, &wstr) {
    #[cfg(windows)]
    if has_drive(path) {
        return (path.slice_to(2), path.slice_from(2));
    }
    (L!(""), path)
}

/// Split the value of a path variable. The native separator is `;`, because of drive letters.
pub fn split_path_list(list: &wstr) -> Vec<WString> {
    #[cfg(windows)]
    if list.contains('\\') || (0..list.len()).any(|i| is_drive_at(list, i)) {
        let mut paths = vec![];
        let mut start = 0;
        for (i, c) in list.chars().chain([';']).enumerate() {
            if c == ';' || c == PATH_ARRAY_SEP && !(i == start + 1 && is_drive_at(list, start)) {
                if i != start {
                    paths.push(path_from_native(&list[start..i]).into_owned());
                }
                start = i + 1;
            }
        }
        return paths;
    }
    list.split(PATH_ARRAY_SEP).map(|s| s.to_owned()).collect()
}

/// Remove the first half of a native line ending (`\r\n`) from a line whose `\n` is gone.
pub fn trim_line_ending<T: PartialEq + From<u8>>(line: &[T]) -> &[T] {
    #[cfg(windows)]
    if let [line @ .., last] = line {
        if *last == T::from(b'\r') {
            return line;
        }
    }
    line
}

/// Whether the path starts with a drive like `C:`.
#[cfg(windows)]
fn has_drive(path: &wstr) -> bool {
    match path.as_char_slice() {
        [drive, ':'] | [drive, ':', '/' | '\\', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

/// Whether an element that starts with a drive begins at this position of a list.
#[cfg(windows)]
fn is_drive_at(list: &wstr, pos: usize) -> bool {
    (pos == 0 || matches!(list.char_at(pos - 1), ';' | PATH_ARRAY_SEP))
        && pos + 2 < list.len()
        && has_drive(&list[pos..])
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn test_path_from_native() {
        let convert = |s: &str| path_from_native(&WString::from_str(s)).to_string();
        assert_eq!(convert(r"C:\dir\file"), "C:/dir/file");
        assert_eq!(convert("c:/dir"), "C:/dir");
        assert_eq!(convert("C:"), "C:/");
        assert_eq!(convert(r"C:\"), "C:/");
        assert_eq!(convert(r"C:\dir\"), "C:/dir/");
        assert_eq!(convert(r"\\server\share"), "//server/share");
        assert_eq!(convert(r"a\b"), "a/b");
        assert_eq!(convert("/c/dir"), "C:/dir");
        assert_eq!(root_len(L!("C:/x")), 3);
        assert_eq!(root_len(L!("/x")), 1);
        assert_eq!(root_len(L!("x")), 0);
        assert_eq!(convert("http://host"), "http://host");
        assert_eq!(convert("host:/dir"), "host:/dir");
    }

    #[test]
    fn test_split_path_list() {
        let split = |s: &str| -> Vec<String> {
            let parts = split_path_list(&WString::from_str(s));
            parts.iter().map(|s| s.to_string()).collect()
        };
        assert_eq!(split(r"C:\a;D:\b c;"), ["C:/a", "D:/b c"]);
        assert_eq!(split("C:/a"), ["C:/a"]);
        assert_eq!(split(r"/c/x:C:\a:/d/b"), ["C:/x", "C:/a", "D:/b"]);
        assert_eq!(split("/c/a:/d/b"), ["/c/a", "/d/b"]);
        assert_eq!(split("a:b:"), ["a", "b", ""]);
    }
}
