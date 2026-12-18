//! Translation between the POSIX-style paths which fish uses and native Windows paths.
//!
//! | fish                | Windows                                              |
//! |---------------------|------------------------------------------------------|
//! | `/c/dir/file`       | `C:\dir\file`                                        |
//! | `C:/dir`, `C:\dir`  | accepted too, also behind a prefix (`/c/cwd/C:/dir`) |
//! | `//server/share`    | `\\server\share`                                     |
//! | `/`                 | a virtual directory which lists the drives           |
//! | `/tmp`              | the user's temporary directory                       |
//! | `/dev/null`         | `NUL`                                                |
//! | `/usr`, `/etc`, …   | as for the MSYS tools in `PATH` (`/bin` is `/usr/bin`) |
//! |                     | or else below the directory of the fish executable   |
use std::{borrow::Cow, ffi::CStr, sync::LazyLock};
use windows_sys::Win32::Storage::FileSystem::{
    GetFullPathNameW, GetLongPathNameW, GetShortPathNameW, GetTempPathW,
};

/// The directory of the running executable; absolute paths without a drive live below it.
static EXE_DIR: LazyLock<String> = LazyLock::new(|| {
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.to_str()?.trim_start_matches(r"\\?\").to_owned()))
        .unwrap_or_else(|| "C:".to_owned())
});

/// The root directory of the MSYS tools in PATH, like those of Git for Windows. Using the same
/// paths as these tools makes `/bin/sh` work.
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

/// The long and the short (8.3) form of [`TEMP_DIR`]: other programs use either.
static TEMP_DIR_FORMS: LazyLock<[String; 2]> = LazyLock::new(|| {
    let temp = wide(&TEMP_DIR);
    let convert = |f: unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32| {
        let mut buf = [0u16; 1024];
        let len = unsafe { f(temp.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return TEMP_DIR.clone();
        }
        String::from_utf16_lossy(&buf[..len])
    };
    [convert(GetLongPathNameW), convert(GetShortPathNameW)]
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

pub fn is_root(path: &str) -> bool {
    !path.is_empty() && path.bytes().all(|b| b == b'/')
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
    if is_root(path) && path.len() != 2 {
        return system_drive() + "\\";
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
            Some(root) => root.clone() + "\\" + first + &tail,
            None => EXE_DIR.clone() + "\\" + first + &tail,
        },
    }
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

/// The reverse of the MSYS mapping in [`to_native`], for paths with forward slashes.
fn from_msys_root(path: &str) -> Option<&str> {
    let rest = strip_prefix_ignore_case(path, MSYS_ROOT.as_deref()?)?;
    let first = rest.strip_prefix('/')?.split('/').next()?;
    // Native \bin is not our /bin, and single letters are drives.
    (first.len() > 1 && !matches!(first, "bin" | "tmp" | "dev")).then(|| rest.trim_end_matches('/'))
}

/// Strips a native prefix from a path with forward slashes.
fn strip_prefix_ignore_case<'a>(path: &'a str, native_prefix: &str) -> Option<&'a str> {
    let start = path.get(..native_prefix.len())?;
    start
        .replace('/', "\\")
        .eq_ignore_ascii_case(native_prefix)
        .then(|| &path[native_prefix.len()..])
}

fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned())
}

/// Translate a native path to fish's form.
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
    if let Some(posix) = from_msys_root(&path) {
        return posix.to_owned();
    }
    for temp in TEMP_DIR_FORMS.iter() {
        if let Some(rest) = strip_prefix_ignore_case(&path, temp) {
            if rest.is_empty() || rest.starts_with('/') {
                return format!("/tmp{}", rest.trim_end_matches('/'));
            }
        }
    }
    let tail = path[2..].trim_end_matches('/');
    format!("/{}{}", path[..1].to_ascii_lowercase(), tail)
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
            .map(|s| from_native(s.trim_matches('"')))
            .collect();
        return Some(parts.join(":"));
    }
    let is_path = matches!(name, "HOME" | "PWD" | "OLDPWD" | "TMPDIR" | "SHELL")
        || name.starts_with("XDG_") && name.ends_with("_HOME");
    (is_path && has_drive(value.as_bytes())).then(|| from_native(value))
}

/// Translate the value of an exported variable for use by a child process.
pub fn env_to_native<'a>(name: &str, value: &'a str) -> Cow<'a, str> {
    if name == "PATH" {
        let parts: Vec<_> = value
            .split(':')
            .filter(|s| !s.is_empty())
            .map(to_native)
            .collect();
        return parts.join(";").into();
    }
    // Only touch values that consist of nothing but absolute paths.
    if value.is_empty() || !value.split(':').all(is_drive_path) {
        return value.into();
    }
    let parts: Vec<_> = value
        .split(':')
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
        assert_eq!(from_native(r"C:\Users\me"), "/c/Users/me");
        assert_eq!(from_native(r"C:\"), "/c");
        assert_eq!(from_native(r"\\?\C:\x"), "/c/x");
        assert_eq!(from_native(r"\\?\UNC\srv\x"), "//srv/x");
        assert_eq!(from_native(r"a\b"), "a/b");
    }

    #[test]
    fn test_args_and_env() {
        assert_eq!(arg_to_native("/c/Windows"), "C:/Windows");
        assert_eq!(arg_to_native("--dir=/c/Windows"), "--dir=C:/Windows");
        assert_eq!(arg_to_native("/c/d"), "/c/d"); // sed
        assert_eq!(arg_to_native("/c"), "/c"); // cmd
        assert_eq!(
            env_from_native("PATH", r"C:\a;D:\b\").as_deref(),
            Some("/c/a:/d/b")
        );
        assert_eq!(env_to_native("PATH", "/c/a:/d/b"), r"C:\a;D:\b");
        assert_eq!(env_to_native("X", "/c/a"), "C:/a");
        assert_eq!(env_to_native("X", "a:b"), "a:b");
    }
}
