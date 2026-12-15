// SPDX-License-Identifier: GPL-3.0-or-later
//! Integration tests for the SigmaOS `nproc` port.

use sigmaos_nproc::{num_processors, parse_dec_u64, parse_omp_threads, DecResult, NprocQuery};
use std::process::{Command, Output};

fn our_nproc(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nproc"))
        .args(args)
        .output()
        .unwrap()
}

fn gnu_nproc(args: &[&str]) -> Output {
    Command::new("nproc").args(args).output().unwrap()
}

#[test]
fn bare_output_is_positive_integer() {
    let out = our_nproc(&[]);
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let n: u64 = s.trim().parse().unwrap();
    assert!(n >= 1);
}

#[test]
fn gnu_parity_counts() {
    for args in [
        &[][..],
        &["--all"][..],
        &["--ignore=1"][..],
        &["--ignore=0"][..],
    ] {
        let ours = our_nproc(args);
        let gnu = gnu_nproc(args);
        assert_eq!(ours.stdout, gnu.stdout, "stdout for {args:?}");
        assert_eq!(ours.status.code(), gnu.status.code());
    }
}

#[test]
fn ignore_clamps_to_one() {
    let out = our_nproc(&["--ignore=999999"]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"1\n");
}

#[test]
fn invalid_number_diagnostic() {
    let out = our_nproc(&["--ignore=abc"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("invalid number"));
    assert!(err.contains("abc"));
    // Fatal path: no Try-help trailer.
    assert!(!err.contains("Try '"));
}

#[test]
fn overflow_number_diagnostic() {
    let out = our_nproc(&["--ignore=99999999999999999999"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("invalid number"));
    assert!(err.contains("too large"));
}

#[test]
fn extra_operand_fails() {
    let out = our_nproc(&["foo"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("extra operand"));
}

#[test]
fn missing_ignore_argument() {
    let out = our_nproc(&["--ignore"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("requires an argument"));
}

#[test]
fn parse_omp_threads_cases() {
    assert_eq!(parse_omp_threads(Some("4")), 4);
    assert_eq!(parse_omp_threads(Some(" 3 ")), 3);
    assert_eq!(parse_omp_threads(Some("3,2")), 3);
    assert_eq!(parse_omp_threads(Some("abc")), 0);
    assert_eq!(parse_omp_threads(Some("")), 0);
    assert_eq!(parse_omp_threads(None), 0);
    assert_eq!(parse_omp_threads(Some("12x")), 0);
}

#[test]
fn parse_dec_u64_cases() {
    assert!(matches!(parse_dec_u64("42"), DecResult::Ok(42)));
    assert!(matches!(parse_dec_u64(" 2"), DecResult::Ok(2)));
    assert!(matches!(parse_dec_u64("+2"), DecResult::Ok(2)));
    assert!(matches!(parse_dec_u64("-1"), DecResult::Invalid));
    assert!(matches!(parse_dec_u64("2 "), DecResult::Invalid));
    assert!(matches!(parse_dec_u64("1K"), DecResult::Invalid));
    assert!(matches!(
        parse_dec_u64("99999999999999999999"),
        DecResult::Overflow
    ));
}

#[test]
fn num_processors_sane() {
    for q in [
        NprocQuery::All,
        NprocQuery::Current,
        NprocQuery::CurrentOverridable,
    ] {
        assert!(num_processors(q) >= 1);
    }
}
