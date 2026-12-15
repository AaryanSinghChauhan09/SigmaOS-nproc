// SPDX-License-Identifier: GPL-3.0-or-later
//! Faithful port of GNU coreutils `nproc` (src/nproc.c + gnulib lib/nproc.c).
//!
//! Reports the number of processing units available to the current
//! process: sched_getaffinity mask, sysconf fallbacks, cgroup v2 CPU
//! quota, and OpenMP environment overrides — in the same precedence
//! order as the reference implementation.

#![warn(missing_docs)]

use std::sync::OnceLock;

const NPROC_MINIMUM: u64 = 1;
const ULONG_MAX: u64 = u64::MAX;

/// Which processor count to query (gnulib `enum nproc_query`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NprocQuery {
    /// Honor OMP env vars, then CPU quota, then current affinity.
    CurrentOverridable,
    /// All configured processors.
    All,
    /// Currently online/available processors.
    Current,
}

/// Number of processors in the affinity mask via sched_getaffinity(2),
/// with the same doubling-buffer strategy as gnulib's CPU_ALLOC loop.
/// Returns 0 when unknown.
fn num_processors_via_affinity_mask() -> u64 {
    // glibc >= 2.6 path: try 1024, 2048, ... CPUs until the kernel
    // accepts the mask size.
    let mut alloc_count: usize = 1024;
    loop {
        // CPU_ALLOC_SIZE(n): round n bits up to whole unsigned longs.
        let nlongs = alloc_count.div_ceil(64);
        let size = nlongs * std::mem::size_of::<u64>();
        let mut buf = vec![0u64; nlongs];
        // SAFETY: buf is a valid writable buffer of `size` bytes; the
        // kernel writes at most `size` bytes of cpumask.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_sched_getaffinity,
                0 as libc::pid_t,
                size,
                buf.as_mut_ptr(),
            )
        };
        // The raw syscall returns the number of bytes written (>0),
        // unlike the glibc wrapper which returns 0 on success.
        if rc >= 0 {
            let count = buf.iter().map(|w| w.count_ones() as u64).sum();
            if count > 0 {
                return count;
            }
            return 0;
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINVAL) {
            return 0;
        }
        alloc_count = alloc_count.saturating_mul(2);
        if alloc_count == 0 {
            return 0;
        }
    }
}

fn sysconf_online() -> i64 {
    // SAFETY: sysconf is always safe to call.
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }
}

fn sysconf_configured() -> i64 {
    // SAFETY: sysconf is always safe to call.
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) }
}

/// Total number of processors for the query. Result is >= 1.
fn num_processors_available(query: NprocQuery) -> u64 {
    if query == NprocQuery::Current {
        let nprocs = num_processors_via_affinity_mask();
        if nprocs > 0 {
            return nprocs;
        }
        let n = sysconf_online();
        if n > 0 {
            return n as u64;
        }
    } else {
        // NPROC_ALL
        let mut nprocs = sysconf_configured();
        // glibc+Linux fixup: when sysconf reports the degenerate 1-or-2
        // values (unmounted /sys//proc), prefer the affinity count.
        if nprocs == 1 || nprocs == 2 {
            let cur = num_processors_via_affinity_mask();
            if cur > nprocs as u64 {
                nprocs = cur as i64;
            }
        }
        if nprocs > 0 {
            return nprocs as u64;
        }
    }
    NPROC_MINIMUM
}

/// Locate the cgroup2 mount point: the usual location first, then a
/// /proc/mounts scan for a `cgroup2` filesystem.
fn cgroup2_mount() -> Option<String> {
    if std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
        return Some("/sys/fs/cgroup".to_string());
    }
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    for line in mounts.lines() {
        // mnt_type is field 3 (0-based) of the mount table entry.
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 3 && fields[2] == "cgroup2" {
            return Some(fields[1].to_string());
        }
    }
    None
}

/// Minimum configured cgroupv2 CPU quota walking up the hierarchy.
/// Returns u64::MAX when unreadable; result is >= 1.
fn get_cgroup2_cpu_quota() -> u64 {
    let Ok(content) = std::fs::read_to_string("/proc/self/cgroup") else {
        return ULONG_MAX;
    };

    // Find our cgroupv2 (unified) hierarchy: lines look like "0::/path".
    let mut cgroup: Option<String> = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("0::/") {
            cgroup = Some(format!("/{rest}"));
            break;
        }
    }
    let Some(mut cgroup) = cgroup else {
        return ULONG_MAX;
    };

    let Some(mount) = cgroup2_mount() else {
        return ULONG_MAX;
    };

    let mut cpu_quota = ULONG_MAX;
    while !cgroup.is_empty() {
        let cpu_max = format!("{mount}{cgroup}/cpu.max");
        if let Ok(data) = std::fs::read_to_string(&cpu_max) {
            if let Some(first) = data.lines().next() {
                if !first.starts_with("max") {
                    let mut it = first.split_whitespace();
                    if let (Some(q), Some(p)) = (it.next(), it.next()) {
                        if let (Ok(quota), Ok(period)) = (q.parse::<i64>(), p.parse::<i64>()) {
                            if period != 0 {
                                let ncpus = quota as f64 / period as f64;
                                if cpu_quota == ULONG_MAX || ncpus < cpu_quota as f64 {
                                    cpu_quota = (ncpus + 0.5) as i64 as u64;
                                    cpu_quota = cpu_quota.max(1);
                                    // nproc returns 1 minimum; no point lower.
                                    if cpu_quota == 1 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Walk back up the hierarchy: strip last component.
        match cgroup.rfind('/') {
            None => break,
            Some(pos) => {
                if pos == 0 && cgroup.len() > 1 {
                    // Iterate on "/" also: "/x" -> "/" keeps non-empty? C:
                    // last_sep == cgroup && *(cgroup+1) -> *(cgroup+1)=0
                    // i.e. "/x" becomes "/" ... then loop ends since
                    // *cgroup == '/' is nonzero; next rfind gives pos 0
                    // with len==1 -> *last_sep=0 -> "" ends.
                    cgroup.truncate(1);
                } else {
                    cgroup.truncate(pos);
                }
            }
        }
    }
    cpu_quota
}

/// cgroupv2 CPU quota honored by the current scheduler, else u64::MAX.
fn cpu_quota() -> u64 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // sched_getscheduler(0): FIFO/RR/DEADLINE (and errors) bypass
        // the cgroup quota.
        // SAFETY: sched_getscheduler is always safe to call.
        let policy = unsafe { libc::sched_getscheduler(0) };
        match policy {
            -1 | libc::SCHED_FIFO | libc::SCHED_RR | libc::SCHED_DEADLINE => ULONG_MAX,
            _ => get_cgroup2_cpu_quota(),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        ULONG_MAX
    }
}

/// Parse an OpenMP environment variable value (OMP_NUM_THREADS /
/// OMP_THREAD_LIMIT). Returns 0 for invalid values.
pub fn parse_omp_threads(threads: Option<&str>) -> u64 {
    let Some(s) = threads else {
        return 0;
    };
    let bytes = s.as_bytes();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    let mut i = 0;
    while i < bytes.len() && is_space(bytes[i]) {
        i += 1;
    }
    if i >= bytes.len() || !bytes[i].is_ascii_digit() {
        return 0;
    }
    // strtoul base 10 with saturation at ULONG_MAX.
    let mut value: u64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add((bytes[i] - b'0') as u64);
        i += 1;
    }
    while i < bytes.len() && is_space(bytes[i]) {
        i += 1;
    }
    if i == bytes.len() {
        return value;
    }
    // Also accept the first value in a nesting level ("N,...").
    if bytes[i] == b',' {
        return value;
    }
    0
}

fn env_omp(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// gnulib `num_processors`: full precedence chain.
pub fn num_processors(query: NprocQuery) -> u64 {
    let mut nproc_limit = ULONG_MAX;
    let mut query = query;

    if query == NprocQuery::CurrentOverridable {
        let omp_threads = parse_omp_threads(env_omp("OMP_NUM_THREADS").as_deref());
        let mut omp_limit = parse_omp_threads(env_omp("OMP_THREAD_LIMIT").as_deref());
        if omp_limit == 0 {
            omp_limit = ULONG_MAX;
        }
        if omp_threads != 0 {
            return omp_threads.min(omp_limit);
        }
        nproc_limit = omp_limit;
        query = NprocQuery::Current;
    }

    if query == NprocQuery::Current && nproc_limit > NPROC_MINIMUM {
        nproc_limit = cpu_quota().min(nproc_limit);
    }

    if nproc_limit > NPROC_MINIMUM {
        let nprocs = num_processors_available(query);
        nproc_limit = nprocs.min(nproc_limit);
    }

    nproc_limit
}

/// Locale-aware quoting for diagnostics (locale_quoting_style):
/// ‘…’ in UTF-8 locales, '…' otherwise.
pub fn lquote(s: &str) -> String {
    static UTF8: OnceLock<bool> = OnceLock::new();
    let utf8 = *UTF8.get_or_init(|| {
        // SAFETY: one-time locale probe, same as gnulib startup.
        unsafe {
            libc::setlocale(libc::LC_ALL, b"\0".as_ptr() as *const libc::c_char);
            let cs = libc::nl_langinfo(libc::CODESET);
            if cs.is_null() {
                return false;
            }
            let v = std::ffi::CStr::from_ptr(cs).to_string_lossy();
            let u = v.to_ascii_uppercase();
            u.contains("UTF-8") || u.contains("UTF8")
        }
    });
    let (lq, rq) = if utf8 {
        ('\u{2018}', '\u{2019}')
    } else {
        ('\'', '\'')
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(lq);
    for c in s.chars() {
        if c == lq || c == rq {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(rq);
    out
}

/// Parse a decimal uintmax for `--ignore=N` (xdectoumax semantics):
/// strtoumax base 10 — leading whitespace and '+' allowed, trailing
/// junk (including whitespace) rejected, '-' rejected, saturation at
/// u64::MAX with an overflow flag.
pub enum DecResult {
    /// Parsed value.
    Ok(u64),
    /// Invalid characters (LONGINT_INVALID).
    Invalid,
    /// Value too large (LONGINT_OVERFLOW).
    Overflow,
}

/// Parse `s` as a decimal uintmax.
pub fn parse_dec_u64(s: &str) -> DecResult {
    let bytes = s.as_bytes();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    let mut i = 0;
    while i < bytes.len() && is_space(bytes[i]) {
        i += 1;
    }
    // xstrtol rejects a leading '-'; strtoumax itself accepts '+'.
    if i < bytes.len() && bytes[i] == b'-' {
        return DecResult::Invalid;
    }
    if i < bytes.len() && bytes[i] == b'+' {
        i += 1;
    }
    let mut value: u64 = 0;
    let mut any = false;
    let mut overflow = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        any = true;
        let d = (bytes[i] - b'0') as u64;
        match value.checked_mul(10).and_then(|v| v.checked_add(d)) {
            Some(v) => value = v,
            None => {
                // strtoumax saturates at ULONG_MAX on overflow.
                overflow = true;
                value = u64::MAX;
            }
        }
        i += 1;
    }
    if !any {
        return DecResult::Invalid;
    }
    if i != bytes.len() {
        return DecResult::Invalid;
    }
    if overflow {
        DecResult::Overflow
    } else {
        DecResult::Ok(value)
    }
}
