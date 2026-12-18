//! Small versions of the Unix tools that fish's own functions use, so that fish works on Windows
//! without other tools. When PATH has no such command, fish runs `fish.exe` with the name of the
//! tool as `argv[0]`. They support the options that fish's functions use.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use crate::env::config_paths::{FishPath, get_fish_path};
use crate::prelude::*;
use crate::wutil::{wbasename, wdirname};
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::time::SystemTime;

pub const TOOLS: &[&str] = &[
    "basename", "cat", "cut", "date", "dirname", "head", "hostname", "ls", "mkdir", "mktemp", "rm",
    "rmdir", "sort", "tail", "tee", "touch", "tr", "uname", "uniq",
];

pub fn is_tool(name: &wstr) -> bool {
    TOOLS.iter().any(|tool| name == *tool)
}

/// The path of fish.exe, which runs the tool `cmd`.
pub fn tool_path(cmd: &wstr) -> Option<WString> {
    if !is_tool(cmd) {
        return None;
    }
    match get_fish_path() {
        FishPath::Absolute(path) => {
            Some(path_from_native(&WString::from_str(&path.to_string_lossy())).into_owned())
        }
        FishPath::LookUpInPath => None,
    }
}

/// Whether a program found in PATH is a Windows program with the name of a tool (like
/// `sort`), which works differently.
pub fn is_windows_program(path: &wstr) -> bool {
    let Ok(root) = std::env::var("SystemRoot") else {
        return false;
    };
    let root = path_from_native(&WString::from_str(&root))
        .to_string()
        .to_lowercase()
        + "/";
    path.to_string().to_lowercase().starts_with(&root)
}

type Res = Result<i32, String>;

/// Run a tool and return its exit status.
pub fn run(name: &str, args: &[String]) -> i32 {
    let res = match name {
        "basename" => basename(args),
        "cat" => cat(args),
        "cut" => cut(args),
        "date" => date(args),
        "dirname" => dirname(args),
        "head" => head_tail(args, true),
        "hostname" => hostname(),
        "ls" => ls(args),
        "mkdir" => mkdir(args),
        "mktemp" => mktemp(args),
        "rm" => rm(args),
        "rmdir" => rmdir(args),
        "sort" => sort(args),
        "tail" => head_tail(args, false),
        "tee" => tee(args),
        "touch" => touch(args),
        "tr" => tr(args),
        "uname" => uname(args),
        "uniq" => uniq(args),
        _ => Err("unknown tool".to_owned()),
    };
    match res {
        Ok(status) => status,
        // Like GNU tools, stop quietly when the reader is gone.
        Err(err) if err.contains("pipe") => 1,
        Err(err) => {
            eprintln!("{name}: {err}");
            2
        }
    }
}

#[derive(Default)]
struct Opts {
    flags: Vec<char>,
    values: Vec<(char, String)>,
    operands: Vec<String>,
}

impl Opts {
    fn has(&self, flag: char) -> bool {
        self.flags.contains(&flag)
    }
    fn value(&self, flag: char) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(f, _)| *f == flag)
            .map(|(_, v)| v.as_str())
    }
}

/// Parse options. `flags` take no value, `valued` take one, `long` maps long names to letters.
fn parse(
    args: &[String],
    flags: &str,
    valued: &str,
    long: &[(&str, char)],
) -> Result<Opts, String> {
    let mut opts = Opts::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            opts.operands.extend(iter.cloned());
            break;
        }
        if let Some(name) = arg.strip_prefix("--") {
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (name, None),
            };
            let &(_, c) = long
                .iter()
                .find(|(l, _)| *l == name)
                .ok_or_else(|| format!("unrecognized option '--{name}'"))?;
            if valued.contains(c) {
                let value = value.or_else(|| iter.next().cloned());
                opts.values.push((
                    c,
                    value.ok_or_else(|| format!("option '--{name}' needs a value"))?,
                ));
            } else {
                opts.flags.push(c);
            }
            continue;
        }
        let Some(chars) = arg.strip_prefix('-').filter(|s| !s.is_empty()) else {
            opts.operands.push(arg.clone());
            continue;
        };
        for (i, c) in chars.char_indices() {
            if valued.contains(c) {
                let rest = &chars[i + c.len_utf8()..];
                let value = if rest.is_empty() {
                    iter.next().cloned()
                } else {
                    Some(rest.to_owned())
                };
                opts.values.push((
                    c,
                    value.ok_or_else(|| format!("option requires an argument -- '{c}'"))?,
                ));
                break;
            } else if flags.contains(c) {
                opts.flags.push(c);
            } else {
                return Err(format!("invalid option -- '{c}'"));
            }
        }
    }
    Ok(opts)
}

fn io_err(err: io::Error) -> String {
    if err.kind() == io::ErrorKind::BrokenPipe {
        return "pipe".to_owned();
    }
    let text = err.to_string();
    // Drop the " (os error N)" that Rust adds.
    match text.rfind(" (os error") {
        Some(pos) => text[..pos].to_owned(),
        None => text,
    }
}

fn open(name: &str) -> io::Result<Box<dyn Read>> {
    if name == "-" {
        Ok(Box::new(io::stdin().lock()))
    } else {
        Ok(Box::new(fs::File::open(name)?))
    }
}

fn read_all(name: &str) -> io::Result<Vec<u8>> {
    let mut data = vec![];
    open(name)?.read_to_end(&mut data)?;
    Ok(data)
}

/// The operands, or "-" for stdin.
fn inputs(operands: &[String]) -> Vec<String> {
    if operands.is_empty() {
        vec!["-".to_owned()]
    } else {
        operands.to_vec()
    }
}

/// Split into lines; the last line may lack a newline.
fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    if data.last() == Some(&b'\n') || data.is_empty() {
        lines.pop();
    }
    lines
}

fn stdout() -> BufWriter<io::StdoutLock<'static>> {
    BufWriter::new(io::stdout().lock())
}

fn cat(args: &[String]) -> Res {
    let opts = parse(args, "u", "", &[])?;
    let mut out = stdout();
    let mut status = 0;
    for name in inputs(&opts.operands) {
        match open(&name).and_then(|mut input| io::copy(&mut input, &mut out)) {
            Ok(_) => (),
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => return Ok(1),
            Err(err) => {
                eprintln!("cat: {name}: {}", io_err(err));
                status = 1;
            }
        }
    }
    out.flush().map_err(io_err)?;
    Ok(status)
}

/// A count for head and tail: `N` or, for tail, `+N` (from line N on).
fn count(value: &str) -> Result<(usize, bool), String> {
    let (digits, from_start) = match value.strip_prefix('+') {
        Some(digits) => (digits, true),
        None => (value.strip_prefix('-').unwrap_or(value), false),
    };
    let n = digits
        .parse()
        .map_err(|_| format!("invalid number: '{value}'"))?;
    Ok((n, from_start))
}

fn head_tail(args: &[String], head: bool) -> Res {
    // -5 means -n 5.
    let args: Vec<String> = args
        .iter()
        .flat_map(|arg| match arg.strip_prefix('-') {
            Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                vec!["-n".to_owned(), n.to_owned()]
            }
            _ => vec![arg.clone()],
        })
        .collect();
    let opts = parse(&args, "qv", "nc", &[("lines", 'n'), ("bytes", 'c')])?;
    let (n, from_start, bytes) = match (opts.value('c'), opts.value('n')) {
        (Some(c), _) => count(c).map(|(n, s)| (n, s, true))?,
        (None, Some(lines)) => count(lines).map(|(n, s)| (n, s, false))?,
        (None, None) => (10, false, false),
    };
    let names = inputs(&opts.operands);
    let mut out = stdout();
    let mut status = 0;
    for (i, name) in names.iter().enumerate() {
        let data = match read_all(name) {
            Ok(data) => data,
            Err(err) => {
                eprintln!(
                    "{}: {name}: {}",
                    if head { "head" } else { "tail" },
                    io_err(err)
                );
                status = 1;
                continue;
            }
        };
        if names.len() > 1 {
            let sep = if i > 0 { "\n" } else { "" };
            writeln!(out, "{sep}==> {name} <==").map_err(io_err)?;
        }
        let part: Vec<&[u8]> = if bytes {
            let len = data.len();
            let range = match (head, from_start) {
                (true, _) => 0..n.min(len),
                (false, true) => n.saturating_sub(1).min(len)..len,
                (false, false) => len.saturating_sub(n)..len,
            };
            vec![&data[range]]
        } else {
            let all = lines(&data);
            let len = all.len();
            let range = match (head, from_start) {
                (true, _) => 0..n.min(len),
                (false, true) => n.saturating_sub(1).min(len)..len,
                (false, false) => len.saturating_sub(n)..len,
            };
            let last_has_newline = data.last() == Some(&b'\n');
            for (j, line) in all[range.clone()].iter().enumerate() {
                out.write_all(line).map_err(io_err)?;
                if range.start + j + 1 < len || last_has_newline {
                    out.write_all(b"\n").map_err(io_err)?;
                }
            }
            vec![]
        };
        for chunk in part {
            out.write_all(chunk).map_err(io_err)?;
        }
    }
    out.flush().map_err(io_err)?;
    Ok(status)
}

/// The leading number of a key, for sort -n.
fn numeric(key: &[u8]) -> f64 {
    let text = String::from_utf8_lossy(key);
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && c == '-')))
        .map_or(text.len(), |(i, _)| i);
    text[..end].parse().unwrap_or(0.0)
}

fn sort(args: &[String]) -> Res {
    let opts = parse(args, "unrfb", "kto", &[])?;
    let mut data = vec![];
    for name in inputs(&opts.operands) {
        let mut part = read_all(&name).map_err(|err| format!("{name}: {}", io_err(err)))?;
        if !part.is_empty() && part.last() != Some(&b'\n') {
            part.push(b'\n');
        }
        data.extend(part);
    }
    let sep = opts
        .value('t')
        .map(|t| t.as_bytes().first().copied().unwrap_or(b'\t'));
    // -k N[,M]: fields N to M (1-based), only the field numbers are supported.
    let fields = match opts.value('k') {
        Some(k) => {
            let field = |s: &str| s.split('.').next().unwrap_or("").parse::<usize>().ok();
            let (from, to) = k.split_once(',').unwrap_or((k, ""));
            Some((field(from).ok_or(format!("invalid key: '{k}'"))?, field(to)))
        }
        None => None,
    };
    let key = |line: &[u8]| -> Vec<u8> {
        let Some((from, to)) = fields else {
            return line.to_vec();
        };
        let parts: Vec<&[u8]> = match sep {
            Some(sep) => line.split(|&b| b == sep).collect(),
            None => line
                .split(|b| b.is_ascii_whitespace())
                .filter(|p| !p.is_empty())
                .collect(),
        };
        let to = to.unwrap_or(parts.len()).min(parts.len());
        let from = from.max(1);
        if from > to {
            return vec![];
        }
        parts[from - 1..to].join(&sep.unwrap_or(b' '))
    };
    let fold = opts.has('f');
    let compare = |a: &[u8], b: &[u8]| {
        let (a, b) = (key(a), key(b));
        if opts.has('n') {
            numeric(&a).total_cmp(&numeric(&b))
        } else if fold {
            a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
        } else {
            a.cmp(&b)
        }
    };
    let mut all = lines(&data);
    all.sort_by(|a, b| compare(a, b).then_with(|| a.cmp(b)));
    if opts.has('r') {
        all.reverse();
    }
    if opts.has('u') {
        all.dedup_by(|a, b| compare(a, b).is_eq());
    }
    let mut out: Box<dyn Write> = match opts.value('o') {
        Some(file) => Box::new(fs::File::create(file).map_err(io_err)?),
        None => Box::new(stdout()),
    };
    for line in all {
        out.write_all(line).map_err(io_err)?;
        out.write_all(b"\n").map_err(io_err)?;
    }
    out.flush().map_err(io_err)?;
    Ok(0)
}

/// A list like `1,3-5,7-` for cut, as 1-based inclusive ranges.
fn ranges(list: &str) -> Result<Vec<(usize, usize)>, String> {
    list.split(',')
        .map(|part| {
            let num = |s: &str, default| {
                if s.is_empty() {
                    Ok(default)
                } else {
                    s.parse().map_err(|_| format!("invalid list: '{list}'"))
                }
            };
            match part.split_once('-') {
                Some((from, to)) => Ok((num(from, 1)?, num(to, usize::MAX)?)),
                None => num(part, 0).map(|n| (n, n)),
            }
        })
        .collect()
}

fn cut(args: &[String]) -> Res {
    let opts = parse(
        args,
        "s",
        "dfcb",
        &[
            ("delimiter", 'd'),
            ("fields", 'f'),
            ("characters", 'c'),
            ("bytes", 'b'),
        ],
    )?;
    let selected =
        |i: usize, list: &[(usize, usize)]| list.iter().any(|&(from, to)| from <= i && i <= to);
    let mut out = stdout();
    for name in inputs(&opts.operands) {
        let data = read_all(&name).map_err(|err| format!("{name}: {}", io_err(err)))?;
        for line in lines(&data) {
            let line = String::from_utf8_lossy(line);
            let result = if let Some(list) = opts.value('f') {
                let list = ranges(list)?;
                let delim = opts
                    .value('d')
                    .and_then(|d| d.chars().next())
                    .unwrap_or('\t');
                if !line.contains(delim) {
                    if opts.has('s') {
                        continue;
                    }
                    line.into_owned()
                } else {
                    let fields: Vec<&str> = line
                        .split(delim)
                        .enumerate()
                        .filter(|(i, _)| selected(i + 1, &list))
                        .map(|(_, f)| f)
                        .collect();
                    fields.join(&delim.to_string())
                }
            } else if let Some(list) = opts.value('c').or(opts.value('b')) {
                let list = ranges(list)?;
                line.chars()
                    .enumerate()
                    .filter(|(i, _)| selected(i + 1, &list))
                    .map(|(_, c)| c)
                    .collect()
            } else {
                return Err("you must specify a list of bytes, characters, or fields".to_owned());
            };
            writeln!(out, "{result}").map_err(io_err)?;
        }
    }
    out.flush().map_err(io_err)?;
    Ok(0)
}

/// Expand a set of tr: escapes, ranges and classes like [:upper:].
fn tr_set(spec: &str) -> Vec<char> {
    let mut chars = vec![];
    let src: Vec<char> = spec.chars().collect();
    let mut i = 0;
    let unescape = |i: &mut usize| -> char {
        let c = src[*i];
        *i += 1;
        if c != '\\' || *i >= src.len() {
            return c;
        }
        let e = src[*i];
        *i += 1;
        match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0'..='7' => {
                let mut value = e.to_digit(8).unwrap();
                while *i < src.len() && value < 32 && src[*i].is_digit(8) {
                    value = value * 8 + src[*i].to_digit(8).unwrap();
                    *i += 1;
                }
                char::from_u32(value).unwrap_or('\0')
            }
            other => other,
        }
    };
    while i < src.len() {
        if src[i] == '[' && src.get(i + 1) == Some(&':') {
            let rest: String = src[i + 2..].iter().collect();
            if let Some(end) = rest.find(":]") {
                let class = &rest[..end];
                let test: fn(&char) -> bool = match class {
                    "alpha" => |c| c.is_ascii_alphabetic(),
                    "digit" => |c| c.is_ascii_digit(),
                    "alnum" => |c| c.is_ascii_alphanumeric(),
                    "upper" => |c| c.is_ascii_uppercase(),
                    "lower" => |c| c.is_ascii_lowercase(),
                    "space" => |c| c.is_ascii_whitespace() || *c == '\x0b',
                    "blank" => |c| *c == ' ' || *c == '\t',
                    "punct" => |c| c.is_ascii_punctuation(),
                    _ => |_| false,
                };
                chars.extend((0u8..128).map(char::from).filter(test));
                i += 2 + class.chars().count() + 2;
                continue;
            }
        }
        let c = unescape(&mut i);
        if src.get(i) == Some(&'-') && i + 1 < src.len() {
            i += 1;
            let end = unescape(&mut i);
            chars.extend(c..=end);
        } else {
            chars.push(c);
        }
    }
    chars
}

fn tr(args: &[String]) -> Res {
    let opts = parse(args, "dsc", "", &[])?;
    let [set1, rest @ ..] = opts.operands.as_slice() else {
        return Err("missing operand".to_owned());
    };
    let set1 = tr_set(set1);
    let set2 = rest.first().map(|s| tr_set(s)).unwrap_or_default();
    let mut input = vec![];
    io::stdin().lock().read_to_end(&mut input).map_err(io_err)?;
    let text = String::from_utf8_lossy(&input);
    let squeeze: &[char] = if set2.is_empty() || opts.has('d') {
        &set1
    } else {
        &set2
    };
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        let in1 = set1.contains(&c) != opts.has('c');
        let c = if opts.has('d') {
            if in1 {
                continue;
            }
            c
        } else if in1 && !set2.is_empty() {
            let pos = set1.iter().position(|&x| x == c).unwrap_or(set1.len() - 1);
            set2[pos.min(set2.len() - 1)]
        } else {
            c
        };
        if opts.has('s') && squeeze.contains(&c) && result.ends_with(c) {
            continue;
        }
        result.push(c);
    }
    let mut out = stdout();
    out.write_all(result.as_bytes()).map_err(io_err)?;
    out.flush().map_err(io_err)?;
    Ok(0)
}

fn uniq(args: &[String]) -> Res {
    let opts = parse(args, "cdu", "", &[])?;
    let data = read_all(opts.operands.first().map_or("-", |s| s)).map_err(io_err)?;
    let mut out: Box<dyn Write> = match opts.operands.get(1) {
        Some(file) => Box::new(fs::File::create(file).map_err(io_err)?),
        None => Box::new(stdout()),
    };
    let all = lines(&data);
    let mut i = 0;
    while i < all.len() {
        let mut j = i + 1;
        while j < all.len() && all[j] == all[i] {
            j += 1;
        }
        let n = j - i;
        if !(opts.has('d') && n == 1 || opts.has('u') && n > 1) {
            if opts.has('c') {
                write!(out, "{n:7} ").map_err(io_err)?;
            }
            out.write_all(all[i]).map_err(io_err)?;
            out.write_all(b"\n").map_err(io_err)?;
        }
        i = j;
    }
    out.flush().map_err(io_err)?;
    Ok(0)
}

fn tee(args: &[String]) -> Res {
    let opts = parse(args, "ai", "", &[("append", 'a')])?;
    let mut files = vec![];
    for name in &opts.operands {
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .append(opts.has('a'))
            .truncate(!opts.has('a'))
            .open(name)
            .map_err(|err| format!("{name}: {}", io_err(err)))?;
        files.push(file);
    }
    let mut stdin = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut buf = [0u8; 8192];
    loop {
        let n = stdin.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            return Ok(0);
        }
        // Keep writing to the files when stdout is gone.
        let _ = out.write_all(&buf[..n]).and_then(|()| out.flush());
        for file in &mut files {
            file.write_all(&buf[..n]).map_err(io_err)?;
        }
    }
}

fn basename(args: &[String]) -> Res {
    let opts = parse(
        args,
        "az",
        "s",
        &[("multiple", 'a'), ("suffix", 's'), ("zero", 'z')],
    )?;
    let suffix = opts.value('s');
    let names: &[String] = if opts.has('a') || suffix.is_some() {
        &opts.operands
    } else {
        match opts.operands.as_slice() {
            [] => return Err("missing operand".to_owned()),
            [name, ..] => std::slice::from_ref(name),
        }
    };
    let suffix = suffix.or(if names.len() == 1 {
        opts.operands.get(1).map(|s| s.as_str())
    } else {
        None
    });
    let end = if opts.has('z') { '\0' } else { '\n' };
    let mut out = stdout();
    for name in names {
        let name = WString::from_str(&name.replace('\\', "/"));
        let mut base = wbasename(&name).to_string();
        if let Some(suffix) = suffix {
            if base.len() > suffix.len() && base.ends_with(suffix) {
                base.truncate(base.len() - suffix.len());
            }
        }
        write!(out, "{base}{end}").map_err(io_err)?;
    }
    out.flush().map_err(io_err)?;
    Ok(0)
}

fn dirname(args: &[String]) -> Res {
    let opts = parse(args, "z", "", &[("zero", 'z')])?;
    if opts.operands.is_empty() {
        return Err("missing operand".to_owned());
    }
    let end = if opts.has('z') { '\0' } else { '\n' };
    let mut out = stdout();
    for name in &opts.operands {
        let name = WString::from_str(&name.replace('\\', "/"));
        write!(out, "{}{end}", wdirname(&name)).map_err(io_err)?;
    }
    out.flush().map_err(io_err)?;
    Ok(0)
}

fn uname(args: &[String]) -> Res {
    let opts = parse(args, "asnrvmpoi", "", &[("all", 'a')])?;
    let mut info: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut info) };
    let text = |field: &[libc::c_char]| {
        let bytes: Vec<u8> = field
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let all = opts.has('a');
    let mut parts = vec![];
    let want = |c| all || opts.has(c);
    if want('s') || opts.flags.is_empty() {
        parts.push(text(&info.sysname));
    }
    if want('n') {
        parts.push(text(&info.nodename));
    }
    if want('r') {
        parts.push(text(&info.release));
    }
    if want('v') {
        parts.push(text(&info.version));
    }
    if want('m') {
        parts.push(text(&info.machine));
    }
    if opts.has('p') || opts.has('i') {
        parts.push(text(&info.machine));
    }
    if want('o') {
        parts.push("Windows".to_owned());
    }
    println!("{}", parts.join(" "));
    Ok(0)
}

fn hostname() -> Res {
    let name = nix::unistd::gethostname().map_err(|err| err.to_string())?;
    println!("{}", name.to_string_lossy());
    Ok(0)
}

/// Format a time with strftime.
fn strftime(time: SystemTime, format: &str) -> String {
    let secs = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    // The UCRT does not know %s.
    let format = format.replace("%s", &secs.to_string());
    let format = std::ffi::CString::new(format).unwrap_or_default();
    let mut buf = vec![0u8; 512];
    let len = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &tm) };
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

fn date(args: &[String]) -> Res {
    let opts = parse(args, "", "", &[])?;
    let format = match opts.operands.as_slice() {
        [] => "%a %b %d %H:%M:%S %Y",
        [format] if format.starts_with('+') => &format[1..],
        _ => return Err("setting the date is not supported".to_owned()),
    };
    println!("{}", strftime(SystemTime::now(), format));
    Ok(0)
}

fn mkdir(args: &[String]) -> Res {
    let opts = parse(args, "pv", "m", &[("parents", 'p'), ("mode", 'm')])?;
    let mut status = 0;
    for name in &opts.operands {
        let res = if opts.has('p') {
            fs::create_dir_all(name)
        } else {
            fs::create_dir(name)
        };
        if let Err(err) = res {
            eprintln!("mkdir: cannot create directory '{name}': {}", io_err(err));
            status = 1;
        }
    }
    Ok(status)
}

fn rmdir(args: &[String]) -> Res {
    let opts = parse(args, "p", "", &[("parents", 'p')])?;
    let mut status = 0;
    for name in &opts.operands {
        let mut dir = name.trim_end_matches('/').to_owned();
        loop {
            if let Err(err) = fs::remove_dir(&dir) {
                eprintln!("rmdir: failed to remove '{dir}': {}", io_err(err));
                status = 1;
                break;
            }
            match dir.rfind('/') {
                Some(pos) if opts.has('p') && pos > 0 => dir.truncate(pos),
                _ => break,
            }
        }
    }
    Ok(status)
}

/// Remove a file; like rm on Unix, a read-only file can be removed.
fn remove_file(name: &str) -> io::Result<()> {
    fs::remove_file(name).or_else(|err| {
        let mut perms = fs::symlink_metadata(name)?.permissions();
        if err.kind() != io::ErrorKind::PermissionDenied || !perms.readonly() {
            return Err(err);
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(name, perms)?;
        fs::remove_file(name)
    })
}

fn rm(args: &[String]) -> Res {
    let opts = parse(
        args,
        "frRdiv",
        "",
        &[("force", 'f'), ("recursive", 'r'), ("dir", 'd')],
    )?;
    let force = opts.has('f');
    let recursive = opts.has('r') || opts.has('R');
    let mut status = 0;
    if opts.operands.is_empty() && !force {
        return Err("missing operand".to_owned());
    }
    for name in &opts.operands {
        let res = match fs::symlink_metadata(name) {
            Err(err) if force && err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => Err(err),
            Ok(md) if md.is_dir() && recursive => fs::remove_dir_all(name),
            Ok(md) if md.is_dir() && opts.has('d') => fs::remove_dir(name),
            Ok(md) if md.is_dir() => {
                eprintln!("rm: cannot remove '{name}': Is a directory");
                status = 1;
                continue;
            }
            Ok(_) => remove_file(name),
        };
        if let Err(err) = res {
            eprintln!("rm: cannot remove '{name}': {}", io_err(err));
            status = 1;
        }
    }
    Ok(status)
}

fn touch(args: &[String]) -> Res {
    let opts = parse(args, "cam", "", &[("no-create", 'c')])?;
    let mut status = 0;
    for name in &opts.operands {
        let res = if fs::metadata(name).is_ok() {
            fs::File::options()
                .write(true)
                .open(name)
                .and_then(|f| f.set_modified(SystemTime::now()))
        } else if opts.has('c') {
            continue;
        } else {
            fs::File::create(name).map(|_| ())
        };
        if let Err(err) = res {
            eprintln!("touch: cannot touch '{name}': {}", io_err(err));
            status = 1;
        }
    }
    Ok(status)
}

fn mktemp(args: &[String]) -> Res {
    let opts = parse(
        args,
        "dqtu",
        "p",
        &[
            ("directory", 'd'),
            ("quiet", 'q'),
            ("dry-run", 'u'),
            ("tmpdir", 'p'),
        ],
    )?;
    let template = opts.operands.first().map_or("tmp.XXXXXXXXXX", |s| s);
    let x_count = template.len() - template.trim_end_matches('X').len();
    if x_count < 3 {
        return Err(format!("too few X's in template '{template}'"));
    }
    let base = if let Some(dir) = opts.value('p') {
        format!("{}/", dir.trim_end_matches('/'))
    } else if opts.has('t') || opts.operands.is_empty() {
        let dir = std::env::var("TMPDIR").ok().filter(|d| !d.is_empty());
        let dir = dir.unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
        format!("{}/", dir.trim_end_matches(['/', '\\']))
    } else {
        String::new()
    };
    let prefix = &template[..template.len() - x_count];
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut seed = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        ^ u64::from(std::process::id()) << 32;
    for _ in 0..100 {
        let mut name = format!("{base}{prefix}");
        for _ in 0..x_count {
            // xorshift
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            name.push(char::from(CHARS[(seed % CHARS.len() as u64) as usize]));
        }
        let res = if opts.has('u') {
            if fs::symlink_metadata(&name).is_ok() {
                continue;
            } else {
                Ok(())
            }
        } else if opts.has('d') {
            fs::create_dir(&name)
        } else {
            fs::File::create_new(&name).map(|_| ())
        };
        match res {
            Ok(()) => {
                println!("{name}");
                return Ok(0);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                if opts.has('q') {
                    return Ok(1);
                }
                return Err(format!("failed to create '{name}': {}", io_err(err)));
            }
        }
    }
    Err("too many attempts".to_owned())
}

fn human(size: u64) -> String {
    let mut value = size as f64;
    for unit in ["", "K", "M", "G", "T"] {
        if value < 1024.0 || unit == "T" {
            return if unit.is_empty() {
                size.to_string()
            } else if value < 10.0 {
                format!("{value:.1}{unit}")
            } else {
                format!("{value:.0}{unit}")
            };
        }
        value /= 1024.0;
    }
    unreachable!()
}

fn ls(args: &[String]) -> Res {
    let opts = parse(
        args,
        "1aAdFlh",
        "",
        &[
            ("all", 'a'),
            ("almost-all", 'A'),
            ("directory", 'd'),
            ("classify", 'F'),
        ],
    )?;
    let names = if opts.operands.is_empty() {
        vec![".".to_owned()]
    } else {
        opts.operands.clone()
    };
    let mut out = stdout();
    let mut status = 0;
    let entry = |out: &mut BufWriter<_>, path: &str, shown: &str| -> io::Result<()> {
        let md = fs::symlink_metadata(path)?;
        let kind = if md.is_symlink() {
            'l'
        } else if md.is_dir() {
            'd'
        } else {
            '-'
        };
        let lower = shown.to_ascii_lowercase();
        let exe = kind == '-'
            && [".exe", ".bat", ".cmd", ".com"]
                .iter()
                .any(|ext| lower.ends_with(ext));
        if opts.has('l') {
            let write = if md.permissions().readonly() {
                '-'
            } else {
                'w'
            };
            let x = if kind == 'd' || exe { 'x' } else { '-' };
            let size = if opts.has('h') {
                human(md.len())
            } else {
                md.len().to_string()
            };
            let time = strftime(
                md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                "%b %d %H:%M",
            );
            write!(out, "{kind}r{write}{x}r-{x}r-{x} {size:>8} {time} ")?;
        }
        out.write_all(shown.as_bytes())?;
        if opts.has('F') {
            let mark = match kind {
                'd' => "/",
                'l' => "@",
                _ if exe => "*",
                _ => "",
            };
            out.write_all(mark.as_bytes())?;
        }
        if opts.has('l') && kind == 'l' {
            if let Ok(target) = fs::read_link(path) {
                write!(out, " -> {}", target.to_string_lossy())?;
            }
        }
        out.write_all(b"\n")
    };
    let (dirs, files): (Vec<&String>, Vec<&String>) = names
        .iter()
        .partition(|name| !opts.has('d') && fs::metadata(name).is_ok_and(|md| md.is_dir()));
    for name in &files {
        if let Err(err) = entry(&mut out, name, name) {
            eprintln!("ls: cannot access '{name}': {}", io_err(err));
            status = 2;
        }
    }
    for (i, dir) in dirs.iter().enumerate() {
        if names.len() > 1 {
            let sep = if i > 0 || !files.is_empty() { "\n" } else { "" };
            writeln!(out, "{sep}{dir}:").map_err(io_err)?;
        }
        let mut entries: Vec<String> = match fs::read_dir(dir) {
            Ok(read) => read
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(err) => {
                eprintln!("ls: cannot open directory '{dir}': {}", io_err(err));
                status = 2;
                continue;
            }
        };
        if opts.has('a') {
            entries.extend([".".to_owned(), "..".to_owned()]);
        } else if !opts.has('A') {
            entries.retain(|e| !e.starts_with('.'));
        }
        entries.sort_by_key(|e| e.to_lowercase());
        for e in entries {
            let path = format!("{}/{e}", dir.trim_end_matches('/'));
            if let Err(err) = entry(&mut out, &path, &e) {
                if err.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(1);
                }
                eprintln!("ls: cannot access '{path}': {}", io_err(err));
                status = 1;
            }
        }
    }
    out.flush().map_err(io_err)?;
    Ok(status)
}
