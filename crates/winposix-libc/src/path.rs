//! Translation between the paths which fish uses and native Windows paths.
//!
//! fish shows native paths with forward slashes (`C:/dir`). As input, it also accepts the forms
//! which Windows and the MSYS tools print:
//!
//! | input                 | Windows                                                  |
//! |-----------------------|----------------------------------------------------------|
//! | `C:/dir`, `C:\dir`    | `C:\dir`, also behind a prefix (`C:/cwd/D:/dir`)          |
//! | `/c/dir`              | `C:\dir`                                                 |
//! | `//server/share`      | `\\server\share`                                         |
//! | `/dev/null`           | `NUL`                                                    |
//! | `/tmp`                | the user's temporary directory, as for the MSYS tools    |
//! | `/usr`, `/etc`, …     | below the root of the MSYS tools in `PATH` (`/bin` is `/usr/bin`) |
//! | other `/dir`          | `\dir` on the drive of the current directory              |
use std::{borrow::Cow, ffi::CStr, sync::LazyLock};
use windows_sys::Win32::{
    Storage::FileSystem::{GetFullPathNameW, GetTempPathW},
    System::Environment::GetCurrentDirectoryW,
};

/// The root directory of the MSYS tools in PATH, like those of Git for Windows. Using the same
/// paths as these tools makes `/bin/sh` and their output work.
static MSYS_ROOT: LazyLock<Option<String>> = LazyLock::new(|| {
    let path = std::env::var("PATH").ok()?;
    let dir = path
        .split(';')
        .map(|dir| dir.trim_end_matches(['\\', '/']))
        .find(|dir| std::path::Path::new(dir).join("msys-2.0.dll").exists())?;
    let lower = dir.replace('/', "\\").to_ascii_lowercase();
    let root = lower
        .strip_suffix(r"\usr\bin")
        .or_else(|| lower.strip_suffix(r"\bin"))?;
    Some(dir[..root.len()].replace('/', "\\"))
});

static TEMP_DIR: LazyLock<String> = LazyLock::new(|| {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetTempPathW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
        .trim_end_matches('\\')
        .to_owned()
});

fn is_sep(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

/// Whether `s` starts with `X:` followed by a separator or the end.
fn has_drive(s: &[u8]) -> bool {
    s.len() >= 2
        && s[0].is_ascii_alphabetic()
        && s[1] == b':'
        && s.get(2).is_none_or(|&b| is_sep(b))
}

/// Translate a path to its native form. Relative paths remain relative.
pub fn to_native(path: &str) -> String {
    let bytes = path.as_bytes();
    // fish joins paths with "$PWD/"; a later drive prefix makes the path absolute again.
    let start = (0..bytes.len())
        .rev()
        .find(|&i| (i == 0 || is_sep(bytes[i - 1])) && has_drive(&bytes[i..]));
    if let Some(start) = start {
        let mut res = path[start..].replace('/', "\\");
        if res.len() == 2 {
            res.push('\\');
        }
        return res;
    }
    if path.starts_with("//") && !path.starts_with("///") || path.starts_with(r"\\") {
        return path.replace('/', "\\");
    }
    let Some(rest) = path.strip_prefix('/') else {
        return path.replace('/', "\\");
    };
    // Rust's PathBuf::join() adds backslashes.
    let rest = rest.trim_start_matches(['/', '\\']);
    let (first, tail) = match rest.find(['/', '\\']) {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, ""),
    };
    let tail = tail.replace('/', "\\");
    match first {
        _ if first.len() == 1 && first.as_bytes()[0].is_ascii_alphabetic() => {
            let tail = if tail.is_empty() { "\\" } else { &tail };
            first.to_ascii_uppercase() + ":" + tail
        }
        "tmp" => TEMP_DIR.clone() + &tail,
        "dev" if tail == "\\null" => "NUL".to_owned(),
        _ => match &*MSYS_ROOT {
            Some(root) if first == "bin" => root.clone() + r"\usr\bin" + &tail,
            Some(root) if !first.is_empty() && std::path::Path::new(root).join(first).exists() => {
                root.clone() + "\\" + first + &tail
            }
            _ => {
                current_drive()
                    + "\\"
                    + rest
                        .trim_end_matches(['/', '\\'])
                        .replace('/', "\\")
                        .as_str()
            }
        },
    }
}

/// The drive of the current directory, like `C:`, or the share of a UNC path.
fn current_drive() -> String {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetCurrentDirectoryW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    let cwd = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    if has_drive(cwd.as_bytes()) {
        return cwd[..2].to_ascii_uppercase();
    }
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned())
}

/// Like [`to_native`], as a nul-terminated wide string which is good for Win32 calls.
pub fn to_wide(path: &str) -> Vec<u16> {
    native_to_wide(&to_native(path))
}

pub fn native_to_wide(native: &str) -> Vec<u16> {
    let wide = wide(native);
    // Win32 limits most paths to 260 characters, unless they are absolute and start with \\?\.
    if wide.len() < 248 || native.starts_with(r"\\") {
        return wide;
    }
    let mut full = vec![0u16; 32768];
    let len = unsafe {
        GetFullPathNameW(
            wide.as_ptr(),
            full.len() as u32,
            full.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    } as usize;
    if len == 0 || len >= full.len() {
        return wide;
    }
    let mut res: Vec<u16> = r"\\?\".encode_utf16().collect();
    res.extend_from_slice(&full[..=len]);
    res
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn cstr(path: &CStr) -> Cow<'_, str> {
    path.to_string_lossy()
}

/// Translate a native path to fish's form: `C:\dir` becomes `C:/dir`.
pub fn from_native(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = if let Some(unc) = path.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    };
    if !has_drive(path.as_bytes()) {
        return path;
    }
    let tail = path[2..].trim_end_matches('/');
    format!(
        "{}:/{}",
        path[..1].to_ascii_uppercase(),
        tail.trim_start_matches('/')
    )
}

/// Translate any path that fish accepts as input to the form that fish shows.
pub fn canonical(path: &str) -> String {
    let bytes = path.as_bytes();
    if has_drive(bytes) && !path.contains('\\') {
        // Already in our form; keep trailing slashes.
        let root = if path.len() == 2 { "/" } else { "" };
        return path[..1].to_ascii_uppercase() + &path[1..] + root;
    }
    if bytes.first() == Some(&b'/') || path.contains('\\') {
        from_native(&to_native(path))
    } else {
        path.to_owned()
    }
}

pub fn from_native_wide(path: &[u16]) -> String {
    from_native(&String::from_utf16_lossy(path))
}

/// Whether the string starts with `/x/`, i.e. names something on a drive.
fn is_drive_path(s: &str) -> bool {
    matches!(s.as_bytes(), [b'/', d, b'/', ..] if d.is_ascii_alphabetic())
}

/// Translate an argument of a native program, if it is a path. Programs may have other uses for
/// slashes (`sed /c/d`), so insist that the file exists or could be created.
pub fn arg_to_native(arg: &str) -> Cow<'_, str> {
    if arg == "/dev/null" {
        return "NUL".into();
    }
    // --option=/c/path
    if arg.starts_with('-') {
        if let Some((opt, value)) = arg.split_once('=') {
            if let Cow::Owned(value) = arg_to_native(value) {
                return format!("{opt}={value}").into();
            }
        }
        return arg.into();
    }
    if !is_drive_path(arg) && !arg.starts_with("/tmp/") && arg != "/tmp" {
        return arg.into();
    }
    let native = to_native(arg);
    let path = std::path::Path::new(&native);
    let creatable = || {
        path.parent()
            .is_some_and(|dir| dir.parent().is_some() && dir.is_dir())
    };
    if path.exists() || creatable() {
        // Most programs accept forward slashes, and those survive another round of unquoting.
        native.replace('\\', "/").into()
    } else {
        arg.into()
    }
}

/// Translate the value of an inherited environment variable.
pub fn env_from_native(name: &str, value: &str) -> Option<String> {
    let is_list = matches!(
        name,
        "PATH" | "CDPATH" | "XDG_DATA_DIRS" | "XDG_CONFIG_DIRS"
    );
    if is_list {
        // A value which has no Windows syntax was set by fish (tests do that).
        if !value.contains(';') && !value.split(':').any(|s| s.contains('\\') || s.len() == 1) {
            return None;
        }
        let parts: Vec<_> = value
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| canonical(s.trim_matches('"')))
            .collect();
        return Some(parts.join(":"));
    }
    let is_path = matches!(name, "HOME" | "PWD" | "OLDPWD" | "TMPDIR" | "SHELL")
        || name.starts_with("XDG_") && name.ends_with("_HOME");
    let bytes = value.as_bytes();
    (is_path && (has_drive(bytes) || bytes.first() == Some(&b'/'))).then(|| canonical(value))
}

/// Split a list like `C:/a:/c/b` at the colons that do not belong to a drive.
fn split_list(value: &str) -> Vec<&str> {
    let mut parts = vec![];
    let mut start = 0;
    for (i, b) in value.bytes().enumerate() {
        if b == b':' && !(i == start + 1 && has_drive(&value.as_bytes()[start..])) {
            parts.push(&value[start..i]);
            start = i + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

/// Translate the value of an exported variable for use by a child process.
pub fn env_to_native<'a>(name: &str, value: &'a str) -> Cow<'a, str> {
    if name == "PATH" {
        let parts: Vec<_> = split_list(value)
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(to_native)
            .collect();
        return parts.join(";").into();
    }
    // Only touch values that consist of nothing but absolute paths.
    let parts = split_list(value);
    let is_abs = |s: &&str| is_drive_path(s) || has_drive(s.as_bytes());
    if value.is_empty() || !parts.iter().all(is_abs) || parts.len() == 1 && !is_drive_path(value) {
        return value.into();
    }
    let parts: Vec<_> = parts
        .into_iter()
        .map(|s| to_native(s).replace('\\', "/"))
        .collect();
    parts.join(";").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_to_native() {
        assert_eq!(to_native("/c/Users/me"), r"C:\Users\me");
        assert_eq!(to_native("/c"), r"C:\");
        assert_eq!(to_native("/c/"), r"C:\");
        assert_eq!(to_native("C:/Users"), r"C:\Users");
        assert_eq!(to_native("/d/cwd/C:/Users"), r"C:\Users");
        assert_eq!(to_native(r"/d/cwd/C:\Users"), r"C:\Users");
        assert_eq!(to_native("//server/share"), r"\\server\share");
        assert_eq!(to_native("a/b"), r"a\b");
        assert_eq!(to_native(r"/tmp\x"), TEMP_DIR.clone() + r"\x");
        assert_eq!(to_native("/dev/null"), "NUL");
        assert_eq!(to_native("foo:bar"), "foo:bar");
    }

    #[test]
    fn test_from_native() {
        assert_eq!(from_native(r"C:\Users\me\"), "C:/Users/me");
        assert_eq!(from_native(r"c:\"), "C:/");
        assert_eq!(from_native("C:"), "C:/");
        assert_eq!(from_native(r"\\?\C:\x"), "C:/x");
        assert_eq!(from_native(r"\\?\UNC\srv\x"), "//srv/x");
        assert_eq!(from_native(r"a\b"), "a/b");
        assert_eq!(canonical("/c/x"), "C:/x");
        assert_eq!(canonical(r"C:\x"), "C:/x");
        assert_eq!(canonical("a/b"), "a/b");
        assert_eq!(canonical("/"), current_drive() + "/");
    }

    #[test]
    fn test_args_and_env() {
        assert_eq!(arg_to_native("/c/Windows"), "C:/Windows");
        assert_eq!(arg_to_native("--dir=/c/Windows"), "--dir=C:/Windows");
        assert_eq!(arg_to_native("/c/d"), "/c/d"); // sed
        assert_eq!(arg_to_native("/c"), "/c"); // cmd
        assert_eq!(
            env_from_native("PATH", r"C:\a;D:\b\").as_deref(),
            Some("C:/a:D:/b")
        );
        assert_eq!(env_to_native("PATH", "/c/a:/d/b"), r"C:\a;D:\b");
        assert_eq!(env_to_native("PATH", "C:/a:D:/b"), r"C:\a;D:\b");
        assert_eq!(env_to_native("X", "/c/a"), "C:/a");
        assert_eq!(env_to_native("X", "C:/a"), "C:/a");
        assert_eq!(env_to_native("X", "C:/a:D:/b"), "C:/a;D:/b");
        assert_eq!(env_to_native("X", "a:b"), "a:b");
        assert_eq!(split_list("C:/a:bb:/c/d:"), ["C:/a", "bb", "/c/d", ""]);
    }
}
