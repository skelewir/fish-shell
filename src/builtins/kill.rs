// Implementation of the kill builtin, for Windows only.
// Native programs have no kill command which knows our process IDs.

use super::prelude::*;
use crate::err_fmt;
use crate::job_group::{JobId, MaybeJobId};
use crate::signal::RawSignal;
use std::num::NonZeroU32;

/// Windows can only terminate other processes, so every signal that ends a process does that.
pub fn kill(parser: &mut Parser, streams: &mut IoStreams, args: &mut [&wstr]) -> BuiltinResult {
    let cmd = args[0];
    let mut args = &args[1..];
    let mut sig = libc::SIGTERM;
    if let [first, rest @ ..] = args {
        let spec = match (first.as_char_slice(), rest) {
            (['-', '-'], _) => None,
            (['-', 's' | 'n'], [spec, ..]) => {
                args = &rest[1..];
                Some(*spec)
            }
            (['-', _, ..], _) => {
                args = rest;
                Some(first.slice_from(1))
            }
            _ => None,
        };
        if let Some(spec) = spec {
            let Some(parsed) = RawSignal::parse(spec) else {
                err_fmt!("Unknown signal '%s'", spec)
                    .cmd(cmd)
                    .finish(streams);
                return Err(STATUS_INVALID_ARGS);
            };
            sig = parsed.code();
        }
    }
    if args.first() == Some(&L!("--")) {
        args = &args[1..];
    }
    if args.is_empty() {
        err_fmt!("Expected a process ID").cmd(cmd).finish(streams);
        return Err(STATUS_INVALID_ARGS);
    }
    let mut result = Ok(SUCCESS);
    for arg in args {
        // A job ID like %1, as `jobs` shows it.
        if arg.chars().next() == Some('%') {
            let job = fish_wcstoi(&arg[1..])
                .ok()
                .and_then(|id| NonZeroU32::new(u32::try_from(id).ok()?))
                .and_then(|id| parser.job_with_id(MaybeJobId(Some(JobId::new(id)))));
            let Some(job) = job else {
                err_fmt!("No suitable job: %s", arg)
                    .cmd(cmd)
                    .finish(streams);
                result = Err(STATUS_CMD_ERROR);
                continue;
            };
            for pid in job.processes().iter().filter_map(|p| p.pid()) {
                unsafe { libc::kill(pid.as_pid_t(), sig) };
            }
            continue;
        }
        let Ok(pid) = fish_wcstoi(arg) else {
            err_fmt!("'%s' is not a valid process ID", arg)
                .cmd(cmd)
                .finish(streams);
            result = Err(STATUS_INVALID_ARGS);
            continue;
        };
        if unsafe { libc::kill(pid, sig) } != 0 {
            err_fmt!("%d: No such process", pid)
                .cmd(cmd)
                .finish(streams);
            result = Err(STATUS_CMD_ERROR);
        }
    }
    result
}
