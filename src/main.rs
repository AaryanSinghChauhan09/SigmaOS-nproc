// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI for the SigmaOS `nproc` port — faithful to GNU coreutils nproc:
//! getopt_long emulation, xdectoumax --ignore parsing, GNU diagnostics.

use sigmaos_nproc::{lquote, num_processors, parse_dec_u64, DecResult, NprocQuery};
use std::env;
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

fn prog() -> String {
    env::args_os()
        .next()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nproc".into())
}

fn usage_full() -> String {
    let p = prog();
    format!(
        r#"Usage: {p} [OPTION]...
Print the number of processing units available to the current process,
which may be less than the number of online processors

      --all      print the number of installed processors
      --ignore=N  if possible, exclude N processing units
      --help        display this help and exit
      --version     output version information and exit

GNU coreutils online help: <https://www.gnu.org/software/coreutils/>
Full documentation <https://www.gnu.org/software/coreutils/nproc>
or available locally via: info '(coreutils) nproc invocation'
"#
    )
}

fn version() -> &'static str {
    "nproc (GNU coreutils) 9.4\n\
Copyright (C) 2023 Free Software Foundation, Inc.\n\
License GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\n\
This is free software: you are free to change and redistribute it.\n\
There is NO WARRANTY, to the extent permitted by law.\n\
\n\
Written by Giuseppe Scrivano.\n"
}

fn try_help() -> String {
    format!("Try '{} --help' for more information.\n", prog())
}

fn fail(msg: &str) -> ExitCode {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{}: {}", prog(), msg);
    let _ = write!(err, "{}", try_help());
    ExitCode::from(1)
}

/// Fatal diagnostic from xdectoumax/xstrtol_fatal: exits immediately
/// without the Try-help line.
fn fatal_number(arg: &str, overflow: bool) -> ExitCode {
    let mut err = std::io::stderr().lock();
    if overflow {
        // xstrtol_fatal reports the overflow with EOVERFLOW's strerror.
        let _ = writeln!(
            err,
            "{}: invalid number: {}: Value too large for defined data type",
            prog(),
            lquote(arg)
        );
    } else {
        let _ = writeln!(err, "{}: invalid number: {}", prog(), lquote(arg));
    }
    ExitCode::from(1)
}

#[derive(Clone, Copy)]
enum LongOpt {
    All,
    Ignore,
    IgnoreEq,
    Help,
    Version,
}

/// Resolve a long option name with GNU getopt_long abbreviation rules.
/// `raw` is the full text after "--" (for diagnostics).
fn resolve_long(name: &str, has_eq: bool, raw: &str) -> Result<LongOpt, String> {
    const OPTS: [(&str, LongOpt); 4] = [
        ("all", LongOpt::All),
        ("ignore", LongOpt::Ignore),
        ("help", LongOpt::Help),
        ("version", LongOpt::Version),
    ];
    if name.is_empty() {
        if has_eq {
            let poss = OPTS
                .iter()
                .map(|(o, _)| format!("'--{o}'"))
                .collect::<Vec<_>>()
                .join(" ");
            return Err(format!(
                "option '--{raw}' is ambiguous; possibilities: {poss}"
            ));
        }
        return Err(String::new()); // unreachable: "--" handled by caller
    }
    let matches: Vec<&(&str, LongOpt)> = OPTS.iter().filter(|(o, _)| o.starts_with(name)).collect();
    if matches.is_empty() {
        return Err(format!("unrecognized option '--{raw}'"));
    }
    // An exact match wins over ambiguity in getopt_long.
    let chosen = if let Some(exact) = matches.iter().find(|(o, _)| *o == name) {
        *exact
    } else if matches.len() > 1 {
        let poss = matches
            .iter()
            .map(|(o, _)| format!("'--{o}'"))
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!(
            "option '--{raw}' is ambiguous; possibilities: {poss}"
        ));
    } else {
        matches[0]
    };
    let (canon, kind) = chosen;
    let takes_arg = matches!(kind, LongOpt::Ignore);
    if has_eq {
        if !takes_arg {
            return Err(format!("option '--{canon}' doesn't allow an argument"));
        }
        return Ok(LongOpt::IgnoreEq);
    }
    Ok(*kind)
}

/// Whether the resolved LC_MESSAGES locale name starts with "en_", which
/// suppresses the translation-bugs line in GNU --help output
/// (coreutils emit_ancillary_info). LC_ALL > LC_MESSAGES > LANG; an
/// "en_*" locale that is not installed resolves to "C" instead.
fn lc_messages_is_en() -> bool {
    let candidate = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "C".to_string());
    candidate.starts_with("en_") && locale_installed(&candidate)
}

fn locale_installed(name: &str) -> bool {
    use std::sync::OnceLock;
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        std::process::Command::new("locale")
            .arg("-a")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    });
    let want = split_locale(name);
    list.iter()
        .map(|e| split_locale(e.trim()))
        .any(|(l, c)| l == want.0 && c == want.1)
}

fn split_locale(name: &str) -> (String, String) {
    match name.split_once('.') {
        Some((l, c)) => (l.to_string(), normalize_codeset(c)),
        None => (name.to_string(), String::new()),
    }
}

fn normalize_codeset(codeset: &str) -> String {
    codeset
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Insert the translation-bugs line after the online-help footer when
/// the locale calls for it, mirroring coreutils emit_ancillary_info().
fn with_translation_line(help: &str) -> String {
    if lc_messages_is_en() {
        return help.to_string();
    }
    const ANCHOR: &str = "GNU coreutils online help: <https://www.gnu.org/software/coreutils/>\n";
    help.replacen(
        ANCHOR,
        &format!("{ANCHOR}Report any translation bugs to <https://translationproject.org/team/>\n"),
        1,
    )
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    let mut mode_all = false;
    let mut ignore: u64 = 0;
    let mut operands: Vec<OsString> = Vec::new();

    // GNU getopt permutes non-options; options may appear anywhere.
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let a = &args[i];
        let bytes = a.as_encoded_bytes();
        if end_opts || bytes.len() < 2 || bytes[0] != b'-' {
            operands.push(a.clone());
            i += 1;
            continue;
        }
        if bytes == b"--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if bytes[1] == b'-' {
            let rest = &bytes[2..];
            let eqpos = rest.iter().position(|&b| b == b'=');
            let (name_b, has_eq) = match eqpos {
                Some(p) => (&rest[..p], true),
                None => (rest, false),
            };
            let name = String::from_utf8_lossy(name_b).into_owned();
            let raw = String::from_utf8_lossy(rest).into_owned();
            let eq_val = eqpos.map(|p| String::from_utf8_lossy(&rest[p + 1..]).into_owned());
            match resolve_long(&name, has_eq, &raw) {
                Ok(LongOpt::Help) => {
                    print!("{}", with_translation_line(&usage_full()));
                    return ExitCode::SUCCESS;
                }
                Ok(LongOpt::Version) => {
                    print!("{}", version());
                    return ExitCode::SUCCESS;
                }
                Ok(LongOpt::All) => mode_all = true,
                Ok(LongOpt::Ignore) => {
                    // Required argument: take next argv element.
                    i += 1;
                    if i >= args.len() {
                        return fail("option '--ignore' requires an argument");
                    }
                    let v = args[i].to_string_lossy().into_owned();
                    match parse_dec_u64(&v) {
                        DecResult::Ok(n) => ignore = n,
                        DecResult::Invalid => return fatal_number(&v, false),
                        DecResult::Overflow => return fatal_number(&v, true),
                    }
                }
                Ok(LongOpt::IgnoreEq) => {
                    let v = eq_val.unwrap_or_default();
                    match parse_dec_u64(&v) {
                        DecResult::Ok(n) => ignore = n,
                        DecResult::Invalid => return fatal_number(&v, false),
                        DecResult::Overflow => return fatal_number(&v, true),
                    }
                }
                Err(e) if e.is_empty() => {}
                Err(e) => return fail(&e),
            }
            i += 1;
            continue;
        }
        // No short options: report the first char as invalid.
        let c = bytes[1] as char;
        return fail(&format!("invalid option -- '{c}'"));
    }

    if let Some(first) = operands.first() {
        let s = first.to_string_lossy();
        return fail(&format!("extra operand {}", lquote(&s)));
    }

    let query = if mode_all {
        NprocQuery::All
    } else {
        NprocQuery::CurrentOverridable
    };
    let mut nproc = num_processors(query);
    if ignore < nproc {
        nproc -= ignore;
    } else {
        nproc = 1;
    }

    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{nproc}");
    ExitCode::SUCCESS
}
