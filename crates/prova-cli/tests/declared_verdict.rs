//! Medium tests for ADR 0040 section 5: a suite declares its verdict with a
//! `pass` and a `fail` pattern. Medium because the verdict combines a real
//! process's output stream, its exit code and the store; a smaller test
//! cannot see the whole-output matching or the stored summary.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

fn workspace(name: &str, toml: &str, script: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-dv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("prova.toml"), toml).unwrap();
    std::fs::write(d.join("boot.sh"), script).unwrap();
    d
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    Command::new(PROVA)
        .args(args)
        .current_dir(dir)
        .env("PROVA_HOME", format!("{}.home", dir.display()))
        .output()
        .expect("run prova")
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn run_json(dir: &Path) -> (Option<i32>, serde_json::Value) {
    let o = prova(dir, &["run", "boot", "--json"]);
    let out = text(&o);
    let last = out
        .lines()
        .rev()
        .find(|l| l.starts_with('{'))
        .unwrap_or("{}");
    (o.status.code(), serde_json::from_str(last).unwrap())
}

/// A long boot log, like a QEMU guest's, then the suite's own success line.
const LOG: &str =
    "i=0; while [ $i -lt 3000 ]; do i=$((i+1)); echo \"[    0.$i] kernel: init step $i\"; done\n";

fn suite(extra: &str) -> String {
    format!("[suite.boot]\nrun = \"sh boot.sh\"\n{extra}\n")
}

fn verdict(s: &serde_json::Value, code: Option<i32>) -> (Option<&str>, Option<i32>) {
    (s["outcome"].as_str(), code)
}

#[test]
fn declared_pass_pattern_in_a_long_log_passes_verified_and_is_quoted() {
    let d = workspace(
        "pass",
        &suite("pass = '^boot-qwen: ok$'"),
        &format!("{LOG}echo 'boot-qwen: ok'\n"),
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
    assert_eq!(s["verified"], true, "{s}");
    assert!(s["notes"].to_string().contains("boot-qwen: ok"), "{s}");
    let human = text(&prova(&d, &["status", "last"]));
    assert!(human.contains("PASSED"), "{human}");
    assert!(!human.contains("unverified"), "{human}");
    assert!(human.contains("pass pattern matched"), "{human}");
    assert!(human.contains("boot-qwen: ok"), "{human}");
}

#[test]
fn declared_missing_pass_line_fails_an_exit_zero() {
    let d = workspace("missing", &suite("pass = '^boot-qwen: ok$'"), LOG);
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert!(
        s["detail"]
            .as_str()
            .unwrap()
            .contains("pass pattern not seen"),
        "{s}"
    );
    assert_eq!(s["verified"], false);
    // The pattern is the reason: the environment is not the suspect.
    let human = text(&prova(&d, &["status", "last"]));
    assert!(human.contains("pass pattern not seen"), "{human}");
    assert!(!human.contains("prova forget"), "{human}");
}

#[test]
fn declared_fail_match_fails_an_exit_zero_and_wins_over_a_pass_match() {
    let d = workspace(
        "failwins",
        &suite("pass = 'boot-qwen: ok'\nfail = 'kernel panic'"),
        &format!("{LOG}echo 'kernel panic - not syncing'\necho 'boot-qwen: ok'\n"),
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    let detail = s["detail"].as_str().unwrap();
    assert!(detail.contains("fail pattern matched"), "{s}");
    assert!(detail.contains("kernel panic - not syncing"), "{s}");
}

#[test]
fn declared_fail_pattern_alone_leaves_a_clean_exit_zero_to_the_exit_code() {
    let d = workspace(
        "failonly",
        &suite("fail = 'kernel panic'"),
        &format!("{LOG}echo done\n"),
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_pass_match_never_excuses_a_non_zero_exit() {
    let d = workspace(
        "exit",
        &suite("pass = 'boot-qwen: ok'"),
        "echo 'boot-qwen: ok'; exit 3\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert_eq!(s["exit_code"], 3);
}

#[test]
fn declared_ansi_coloured_success_line_matches() {
    let d = workspace(
        "ansi",
        &suite("pass = '^boot-qwen: ok$'"),
        "printf '\\033[1;32mboot-qwen: ok\\033[0m\\n'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_line_beyond_the_kept_excerpt_still_counts() {
    // The success line is in the middle of 60000 lines: neither the tail
    // nor the distilled excerpt holds it.
    let d = workspace(
        "middle",
        &suite("pass = '^MIDDLE-OK$'"),
        "i=0; while [ $i -lt 60000 ]; do i=$((i+1)); [ $i -eq 30000 ] && echo MIDDLE-OK; echo \"line $i\"; done\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
    assert!(s["notes"].to_string().contains("MIDDLE-OK"), "{s}");
}

#[test]
fn declared_last_line_without_a_newline_counts() {
    let d = workspace(
        "nonewline",
        &suite("pass = '^boot-qwen: ok$'"),
        "printf 'boot-qwen: ok'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_pattern_on_stderr_counts() {
    let d = workspace(
        "stderr",
        &suite("pass = '^boot-qwen: ok$'"),
        "echo 'boot-qwen: ok' >&2\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_patterns_apply_with_recognised_tests_and_contradictions_still_fail() {
    let tests = "echo 'test a ... ok'; echo 'test result: ok. 1 passed; 0 failed; 0 ignored'\n";
    // Tests recognised, pass pattern declared and not seen: fails.
    let d = workspace("tests-missing", &suite("pass = 'all good'"), tests);
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert!(
        s["detail"]
            .as_str()
            .unwrap()
            .contains("pass pattern not seen"),
        "{s}"
    );
    // Seen: passes, verified.
    let d = workspace(
        "tests-seen",
        &suite("pass = 'all good'"),
        &format!("{tests}echo 'all good'\n"),
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
    assert_eq!(s["verified"], true, "{s}");
    // The framework's own summary contradicts the pass: the pattern is no way out.
    let d = workspace(
        "tests-contradicted",
        &suite("pass = 'all good'"),
        "echo 'test a ... ok'; echo 'test result: FAILED. 1 passed; 1 failed; 0 ignored'; echo 'all good'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
}

#[test]
fn declared_none_means_the_headline_says_the_verdict_is_the_exit_code() {
    let d = workspace("nopat", &suite(""), "echo hello\n");
    let human = text(&prova(&d, &["run", "boot"]));
    assert!(human.contains("verdict from exit code only"), "{human}");
}

#[test]
fn declared_bad_regex_is_a_usage_error_naming_the_suite() {
    let d = workspace("bad", &suite("pass = '('"), "echo hi\n");
    for args in [&["run", "boot"][..], &["run", "boot", "--detach"][..]] {
        let o = prova(&d, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(err.contains("suite boot") && err.contains("pass"), "{err}");
    }
}

/// `prova adopt` proposes `pass` for a suite whose earlier run saw no test
/// and ended on a success line; otherwise it says a pattern can be declared.
#[test]
fn declared_adopt_proposes_the_success_line_of_an_opaque_run() {
    let d = workspace("adopt", "", "");
    std::fs::remove_file(d.join("prova.toml")).unwrap();
    std::fs::write(
        d.join("Makefile"),
        "test:\n\techo booting\n\techo boot-qwen: ok\n",
    )
    .unwrap();
    let ran = prova(&d, &["run", "--", "make", "test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", text(&ran));
    let v: serde_json::Value =
        serde_json::from_str(&text(&prova(&d, &["adopt", "--json"]))).unwrap();
    let toml = v["toml"].as_str().unwrap();
    assert!(toml.contains("pass = '^boot\\-qwen: ok$'"), "{toml}");
    // What is proposed loads, and is a valid declaration.
    std::fs::write(d.join("prova.toml"), toml).unwrap();
    let again = prova(&d, &["run", "default", "--json"]);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again));
}

#[test]
fn declared_adopt_only_says_a_pattern_can_be_declared_when_the_last_line_is_no_success_line() {
    let d = workspace("adopt-note", "", "");
    std::fs::remove_file(d.join("prova.toml")).unwrap();
    std::fs::write(
        d.join("Makefile"),
        "test:\n\techo booting\n\techo finished with 2 warnings\n",
    )
    .unwrap();
    prova(&d, &["run", "--", "make", "test"]);
    let v: serde_json::Value =
        serde_json::from_str(&text(&prova(&d, &["adopt", "--json"]))).unwrap();
    let toml = v["toml"].as_str().unwrap();
    assert!(!toml.contains("\npass ="), "{toml}");
    assert!(toml.contains("pass = \"<regex>\""), "{toml}");
}
