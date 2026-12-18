use fish_winposix_libc::{fd, path};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

pub use std::env::*;

/// Like on Unix, fish expects variables such as PATH to have this very name.
fn import(name: &str, value: OsString) -> (OsString, OsString) {
    let name = if name.eq_ignore_ascii_case("PATH") {
        "PATH"
    } else {
        name
    };
    let value = match path::env_from_native(name, &value.to_string_lossy()) {
        Some(value) => value.into(),
        None => value,
    };
    (name.into(), value)
}

pub fn vars_os() -> impl Iterator<Item = (OsString, OsString)> {
    let has_home = std::env::var_os("HOME").is_some();
    let home = std::env::var_os("USERPROFILE").filter(|_| !has_home);
    std::env::vars_os()
        // The current directories of other drives are stored in variables like "=C:".
        .filter(|(name, _)| !name.as_encoded_bytes().starts_with(b"="))
        .chain(home.map(|home| ("HOME".into(), home)))
        .map(|(name, value)| import(&name.to_string_lossy(), value))
}

pub fn var_os(name: impl AsRef<OsStr>) -> Option<OsString> {
    let name = name.as_ref();
    let value = std::env::var_os(name)?;
    Some(import(&name.to_string_lossy(), value).1)
}

pub fn args_os() -> std::env::ArgsOs {
    // This is the first thing that our programs call.
    fd::init();
    std::env::args_os()
}

pub fn current_dir() -> io::Result<PathBuf> {
    let dir = std::env::current_dir()?;
    Ok(path::from_native(&dir.to_string_lossy()).into())
}

pub fn set_current_dir(dir: impl AsRef<Path>) -> io::Result<()> {
    std::env::set_current_dir(path::to_native(&dir.as_ref().to_string_lossy()))
}

pub fn temp_dir() -> PathBuf {
    path::from_native(&std::env::temp_dir().to_string_lossy()).into()
}
