use fish_build_helper::{
    env_var, fish_build_dir, target_os, target_os_is_apple, target_os_is_bsd, target_os_is_cygwin,
    workspace_root,
};
use rsconf::Target;
#[cfg(not(windows))]
use std::path::{Path, PathBuf};

fn main() {
    let is_nightly =
        rustc_version::version_meta().unwrap().channel == rustc_version::Channel::Nightly;
    rsconf::declare_cfg("nightly", is_nightly);

    setup_paths();

    // Add our default to enable tools that don't go through CMake, like "cargo test" and the
    // language server.

    rsconf::set_env_value(
        "FISH_RESOLVED_BUILD_DIR",
        // If set by CMake, this might include symlinks. Since we want to compare this to the
        // dir fish is executed in we need to canonicalize it.
        without_verbatim_prefix(fish_build_dir().canonicalize().unwrap().to_str().unwrap()),
    );

    // We need to canonicalize (i.e. realpath) the manifest dir because we want to be able to
    // compare it directly as a string at runtime.
    rsconf::set_env_value(
        "CARGO_MANIFEST_DIR",
        without_verbatim_prefix(workspace_root().canonicalize().unwrap().to_str().unwrap()),
    );

    // Some build info
    rsconf::set_env_value("BUILD_TARGET_TRIPLE", &env_var("TARGET").unwrap());
    rsconf::set_env_value("BUILD_HOST_TRIPLE", &env_var("HOST").unwrap());
    rsconf::set_env_value("BUILD_PROFILE", &env_var("PROFILE").unwrap());

    // Per https://doc.rust-lang.org/cargo/reference/build-scripts.html#inputs-to-the-build-script,
    // the source directory is the current working directory of the build script
    rsconf::set_env_value("FISH_BUILD_VERSION", &get_version());

    fish_build_helper::rebuild_if_embedded_path_changed("share");

    let build = cc::Build::new();
    let mut target = Target::new_from(build).unwrap();
    // Keep verbose mode on until we've ironed out rust build script stuff
    target.set_verbose(true);
    detect_cfgs(&mut target);

    // The default is 1 MiB, which is not enough for MAX_EVAL_DEPTH etc.
    if target_os() == "windows" {
        if env_var("CARGO_CFG_TARGET_ENV").as_deref() == Some("msvc") {
            println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        } else {
            println!("cargo:rustc-link-arg-bins=-Wl,--stack,8388608");
        }
    }

    if env_var("CARGO_FEATURE_BUSYBOX").is_some() {
        build_busybox();
    }

    #[cfg(all(target_env = "gnu", target_feature = "crt-static"))]
    compile_error!(
        "Statically linking against glibc has unavoidable crashes and is unsupported. Use dynamic linking or link statically against musl."
    );
}

/// Check target system support for certain functionality dynamically when the build is invoked,
/// without their having to be explicitly enabled in the `cargo build --features xxx` invocation.
///
/// We are using [`rsconf::enable_cfg()`] instead of [`rsconf::enable_feature()`] as rust features
/// should be used for things that a user can/would reasonably enable or disable to tweak or coerce
/// behavior, but here we are testing for whether or not things are supported altogether.
///
/// This can be used to enable features that we check for and conditionally compile according to in
/// our own codebase, but [can't be used to pull in dependencies](0) even if they're gated (in
/// `Cargo.toml`) behind a feature we just enabled.
///
/// [0]: https://github.com/rust-lang/cargo/issues/5499
fn detect_cfgs(target: &mut Target) {
    for (name, handler) in [
        // Ignore the first entry, it just sets up the type inference.
        ("", &(|_: &Target| false) as &dyn Fn(&Target) -> bool),
        ("apple", &(|_| target_os_is_apple())),
        ("bsd", &(|_| target_os_is_bsd())),
        ("cygwin", &(|_| target_os_is_cygwin())),
        ("have_eventfd", &|target| target.has_header("sys/eventfd.h")),
        ("have_localeconv_l", &|target| {
            target.has_symbol("localeconv_l")
        }),
        // TODO(MSRV>=1.101) Remove this.
        ("have_getexecpath", &|target| {
            target_os().as_str() == "openbsd" && target.has_symbol("getexecpath")
        }),
        ("have_posix_spawn", &|target| {
            if matches!(target_os().as_str(), "openbsd" | "android") {
                // OpenBSD's posix_spawn returns status 127 instead of erroring with ENOEXEC when faced with a
                // shebang-less script. Disable posix_spawn on OpenBSD.
                //
                // Android is broken for unclear reasons
                false
            } else if target_os() == "windows" {
                true // fish-winposix-libc
            } else {
                target.has_header("spawn.h")
            }
        }),
        ("small_main_stack", &has_small_stack),
        ("solarish", &|_target| {
            matches!(target_os().as_str(), "illumos" | "solaris")
        }),
        ("using_cmake", &|_| {
            option_env!("FISH_CMAKE_BINARY_DIR").is_some()
        }),
    ] {
        rsconf::declare_cfg(name, handler(target));
    }
}

/// Rust sets the stack size of newly created threads to a sane value, but is at at the mercy of the
/// OS when it comes to the size of the main stack. Some platforms we support default to a tiny
/// 0.5 MiB main stack, which is insufficient for fish's MAX_EVAL_DEPTH/MAX_STACK_DEPTH values.
///
/// 0.5 MiB is small enough that we'd have to drastically reduce MAX_STACK_DEPTH to less than 10, so
/// we instead use a workaround to increase the main thread size.
fn has_small_stack(_: &Target) -> bool {
    #[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "netbsd")))]
    return false;

    // NetBSD 10 also needs this but can't find pthread_get_stacksize_np.
    #[cfg(target_os = "netbsd")]
    return true;

    #[cfg(any(target_os = "ios", target_os = "macos"))]
    {
        use core::ffi;

        unsafe extern "C" {
            unsafe fn pthread_get_stacksize_np(thread: *const ffi::c_void) -> usize;
            unsafe fn pthread_self() -> *const ffi::c_void;
        }

        // build.rs is executed on the main thread, so we are getting the main thread's stack size.
        // Modern macOS versions default to an 8 MiB main stack but legacy OS X have a 0.5 MiB one.
        let stack_size = unsafe { pthread_get_stacksize_np(pthread_self()) };
        const TWO_MIB: usize = 2 * 1024 * 1024 - 1;
        stack_size <= TWO_MIB
    }
}

fn setup_paths() {
    #[cfg(windows)]
    use unix_path::{Path, PathBuf};

    fn overridable_path(
        env_var_name: &str,
        f: impl FnOnce(Option<String>) -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        rsconf::rebuild_if_env_changed(env_var_name);
        let maybe_path = f(env_var(env_var_name));
        if let Some(path) = maybe_path.as_ref() {
            rsconf::set_env_value(env_var_name, path.to_str().unwrap());
        }
        maybe_path
    }

    fn join_if_relative(parent_if_relative: &Path, path: String) -> PathBuf {
        let path = PathBuf::from(path);
        if path.is_relative() {
            parent_if_relative.join(path)
        } else {
            path
        }
    }

    let prefix = overridable_path("PREFIX", |env_prefix| {
        Some(PathBuf::from(env_prefix.unwrap_or("/usr/local".to_owned())))
    })
    .unwrap();

    overridable_path("SYSCONFDIR", |env_sysconfdir| {
        Some(join_if_relative(
            &prefix,
            env_sysconfdir.unwrap_or("/etc/".to_owned()),
        ))
    });

    let datadir = overridable_path("DATADIR", |env_datadir| {
        env_datadir.map(|p| join_if_relative(&prefix, p))
    });
    overridable_path("BINDIR", |env_bindir| {
        env_bindir.map(|p| join_if_relative(&prefix, p))
    });
    overridable_path("DOCDIR", |env_docdir| {
        env_docdir.map(|p| {
            join_if_relative(
                &datadir
                    .expect("Setting DOCDIR without setting DATADIR is not currently supported"),
                p,
            )
        })
    });
}

/// On Windows, canonicalize() adds this prefix, which disables the support for forward slashes.
fn without_verbatim_prefix(path: &str) -> &str {
    path.trim_start_matches(r"\\?\")
}

fn get_version() -> String {
    use std::process::Command;
    // Same as the script below.
    #[cfg(windows)]
    {
        let version = env_var("CARGO_PKG_VERSION").unwrap();
        let described = Command::new("git")
            .args(["describe", "--always", "--dirty"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8(output.stdout).unwrap().trim().to_owned());
        match described {
            Some(described) if described.starts_with(&version) => described,
            Some(described) => format!("{version}-g{described}"),
            None => version,
        }
    }
    #[cfg(not(windows))]
    String::from_utf8(
        Command::new("build_tools/git_version_gen.sh")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim_ascii_end()
    .to_owned()
}

/// Build busybox-w32 (see its msvc/build.sh) as a library for the `busybox` feature.
fn build_busybox() {
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    assert_eq!(target_os(), "windows", "the busybox feature needs Windows");
    println!("cargo:rerun-if-env-changed=FISH_BUSYBOX_DIR");
    let dir = std::path::PathBuf::from(
        env_var("FISH_BUSYBOX_DIR").expect("the busybox feature needs FISH_BUSYBOX_DIR"),
    );
    println!("cargo:rerun-if-changed={}", dir.display());
    let out = std::path::PathBuf::from(env_var("OUT_DIR").unwrap()).join("busybox");
    std::fs::create_dir_all(&out).unwrap();
    let lines = |name: &str| -> Vec<String> {
        std::fs::read_to_string(dir.join(name))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let run = |cmd: &mut Command| {
        let status = cmd.current_dir(&dir).status().unwrap();
        assert!(status.success(), "{cmd:?} failed");
    };

    // The same C runtime as Rust.
    let crt_static = env_var("CARGO_CFG_TARGET_FEATURE").is_some_and(|f| f.contains("crt-static"));
    let mut cflags = lines("msvc/cflags.txt");
    cflags.push(format!(
        "-fms-runtime-lib={}",
        if crt_static { "static" } else { "dll" }
    ));
    let sources = lines("msvc/sources.txt");
    let objs: Vec<_> = sources
        .iter()
        .map(|src| out.join(src.replace('/', "__")).with_extension("o"))
        .collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let (Some(src), Some(obj)) = (sources.get(i), objs.get(i)) else {
                        break;
                    };
                    let mut cmd = Command::new("clang");
                    cmd.args(&cflags);
                    if src == "libbb/appletlib.c" {
                        cmd.arg("-Dmain=busybox_entry");
                    }
                    run(cmd.arg("-c").arg(src).arg("-o").arg(obj));
                }
            });
        }
    });
    // A response file: the command line would be too long.
    let rsp = out.join("objs.rsp");
    let quoted: Vec<_> = objs
        .iter()
        .map(|obj| format!("\"{}\"", obj.display()))
        .collect();
    std::fs::write(&rsp, quoted.join("\n")).unwrap();
    let lib = out.join("busybox.lib");
    run(Command::new("llvm-lib")
        .arg(format!("/out:{}", lib.display()))
        .arg(format!("@{}", rsp.display())));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=busybox");
    for lib in [
        "ws2_32", "bcrypt", "secur32", "user32", "advapi32", "shell32", "userenv", "psapi",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }

    // The manifest in the resources sets the UTF-8 code page, which busybox needs.
    let res = out.join("resources.res");
    run(Command::new("llvm-rc")
        .args(lines("msvc/gen/rcflags.txt"))
        .arg("-fo")
        .arg(&res)
        .arg("win32/resources/resources.rc"));
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
