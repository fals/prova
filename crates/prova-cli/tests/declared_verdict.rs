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
        &suite("pass = '^boot-qwen: ok$'\nfail = 'kernel panic'"),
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
        &suite("pass = '^boot-qwen: ok$'"),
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
    let d = workspace("tests-missing", &suite("pass = '^all good$'"), tests);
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
        &suite("pass = '^all good$'"),
        &format!("{tests}echo 'all good'\n"),
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
    assert_eq!(s["verified"], true, "{s}");
    // The framework's own summary contradicts the pass: the pattern is no way out.
    let d = workspace(
        "tests-contradicted",
        &suite("pass = '^all good$'"),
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
    // Never live: the user confirms the line appears only on success.
    assert!(toml.contains("\n# pass = '^boot\\-qwen: ok$'"), "{toml}");
    assert!(!toml.contains("\npass ="), "{toml}");
    // Uncommented, it is a valid declaration.
    std::fs::write(d.join("prova.toml"), toml.replace("\n# pass =", "\npass =")).unwrap();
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

/// Review of #166: a line that prints on every run is no evidence. adopt must
/// not write it live, nor propose a generic word or a line after failure text.
#[test]
fn declared_adopt_never_writes_a_line_that_prints_after_a_failure() {
    let d = workspace("adopt-fail", "", "");
    std::fs::remove_file(d.join("prova.toml")).unwrap();
    std::fs::write(
        d.join("Makefile"),
        "test:\n\t-sh -c \"echo boot failed: no kernel; exit 1\"\n\t@echo Done\n",
    )
    .unwrap();
    let ran = prova(&d, &["run", "--", "make", "test"]);
    assert_eq!(ran.status.code(), Some(0), "{}", text(&ran));
    let v: serde_json::Value =
        serde_json::from_str(&text(&prova(&d, &["adopt", "--json"]))).unwrap();
    let toml = v["toml"].as_str().unwrap();
    assert!(!toml.contains("pass = '"), "{toml}");
    let w = prova(&d, &["adopt", "--write"]);
    assert!(w.status.success(), "{}", text(&w));
    let written = std::fs::read_to_string(d.join("prova.toml")).unwrap();
    assert!(!written.contains("\npass ="), "{written}");
}

#[test]
fn declared_adopt_does_not_propose_a_generic_word() {
    let d = workspace("adopt-generic", "", "");
    std::fs::remove_file(d.join("prova.toml")).unwrap();
    std::fs::write(d.join("Makefile"), "test:\n\t@echo booting\n\t@echo Done\n").unwrap();
    prova(&d, &["run", "--", "make", "test"]);
    let v: serde_json::Value =
        serde_json::from_str(&text(&prova(&d, &["adopt", "--json"]))).unwrap();
    assert!(!v["toml"].as_str().unwrap().contains("pass = '"), "{v}");
}

#[test]
fn declared_a_pattern_matching_nothing_at_all_is_refused_at_load() {
    for (field, pat) in [("pass", ""), ("pass", ".*"), ("fail", "x*"), ("fail", "")] {
        let d = workspace("empty", &suite(&format!("{field} = '{pat}'")), "echo ok\n");
        let o = prova(&d, &["run", "boot"]);
        assert_eq!(o.status.code(), Some(2), "{field} {pat:?}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.contains("suite boot") && err.contains(field) && err.contains("empty"),
            "{err}"
        );
    }
}

#[test]
fn declared_each_carriage_return_segment_of_a_line_is_matched() {
    let d = workspace(
        "cr",
        &suite("pass = '^boot-qwen: ok$'\nfail = '^FATAL'"),
        "printf 'progress 50%%\\rFATAL: disk gone\\n'; echo 'boot-qwen: ok'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert!(
        s["detail"].as_str().unwrap().contains("FATAL: disk gone"),
        "{s}"
    );
    // And a success line redrawn over progress counts.
    let d = workspace(
        "cr-pass",
        &suite("pass = '^boot-qwen: ok$'"),
        "printf 'booting 99%%\\rboot-qwen: ok\\n'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_pass_line_does_not_verify_a_selection_that_ran_no_test() {
    let d = workspace(
        "select",
        &suite("select = \"sh boot.sh {filter}\"\npass = '^boot-qwen: ok$'"),
        "echo 'boot-qwen: ok'\n",
    );
    let o = prova(&d, &["run", "boot", "--select", "nosuchtest", "--json"]);
    let out = text(&o);
    let last = out.lines().rev().find(|l| l.starts_with('{')).unwrap();
    let s: serde_json::Value = serde_json::from_str(last).unwrap();
    assert_eq!(s["verified"], false, "{s}");
    assert!(s["warnings"].to_string().contains("nosuchtest"), "{s}");
    // The whole suite is verified by the line.
    let (_, whole) = run_json(&d);
    assert_eq!(whole["verified"], true, "{whole}");
}

#[test]
fn declared_a_pass_pattern_any_generic_line_matches_is_refused_at_load() {
    for pat in [".", "\\w", "\\b", "[\\s\\S]", "\\S"] {
        let d = workspace(
            "generic",
            &suite(&format!("pass = '{pat}'")),
            "echo hello\n",
        );
        let o = prova(&d, &["run", "boot"]);
        assert_eq!(o.status.code(), Some(2), "{pat:?}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.contains("suite boot") && err.contains("pass") && err.contains("generic line"),
            "{err}"
        );
    }
    // A broad `fail` errs safe: it is allowed.
    let d = workspace("broad-fail", &suite("fail = 'rror'"), "echo hello\n");
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn declared_pass_is_matched_on_what_a_terminal_shows_and_fail_on_every_segment() {
    // The success text was overwritten by the line after it.
    let d = workspace(
        "cr-overwritten",
        &suite("pass = '^boot-qwen: ok$'"),
        "printf 'boot-qwen: ok\\rboot failed!!!\\n'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert!(
        s["detail"]
            .as_str()
            .unwrap()
            .contains("pass pattern not seen"),
        "{s}"
    );
}

/// RC1 blocker: an unanchored `pass` matched make's echo of the recipe line
/// and verified a run whose script exited 1. Medium: a real `make` and a
/// real process decide what is echoed; no smaller test sees that.
#[test]
fn an_unanchored_pass_is_a_usage_error_naming_the_suite_and_the_field() {
    let d = workspace(
        "unanchored",
        &suite("pass = 'ALL TESTS PASSED'"),
        "echo hi\n",
    );
    for args in [&["run", "boot"][..], &["run", "boot", "--detach"][..]] {
        let o = prova(&d, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.contains("suite boot")
                && err.contains("`pass`")
                && err.contains("anchor it to the start of the line the success prints")
                && err.contains("command echo or a shell trace"),
            "{err}"
        );
    }
    // A flag group before the anchor is fine.
    let d = workspace(
        "flagged",
        &suite("pass = '(?i)^all tests passed$'"),
        "echo 'ALL TESTS PASSED'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}

#[test]
fn an_anchored_pass_is_not_fooled_by_makes_echo_or_a_shell_trace() {
    // make echoes the recipe line, which contains the text but starts with `if`.
    let d = workspace(
        "make-echo",
        &suite("pass = '^ALL TESTS PASSED'"),
        "make -f Makefile test\n",
    );
    std::fs::write(
        d.join("Makefile"),
        "test:\n\tif ./run.sh; then echo \"ALL TESTS PASSED\"; else echo; fi\n",
    )
    .unwrap();
    std::fs::write(d.join("run.sh"), "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(
        d.join("run.sh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
    assert!(
        s["detail"]
            .as_str()
            .unwrap()
            .contains("pass pattern not seen"),
        "{s}"
    );
    // A `set -x` trace of an assignment carries the text but not at line start.
    let d = workspace(
        "set-x",
        &suite("pass = '^ALL TESTS PASSED'"),
        "set -x\nPASS_MSG='ALL TESTS PASSED'\nexit 0\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{s}");
}

/// Where a matched line can come from, and what an anchored `pass` does:
/// the command's own success line (matches), a command echo (starts with the
/// command, no match), a shell trace (starts with `+`, no match), a nested
/// tool's indented or prefixed copy (no match), stderr (matches), another
/// process of the command (matches: any line any process prints counts, said
/// in docs/scope.md).
#[test]
fn an_anchored_pass_does_not_match_a_prefixed_or_indented_copy_of_the_line() {
    for (name, script) in [
        ("indented", "echo '  ALL TESTS PASSED'\n"),
        ("prefixed", "echo 'make[1]: ALL TESTS PASSED'\n"),
        ("traced", "set -x\nPASS='ALL TESTS PASSED'\n"),
    ] {
        let d = workspace(name, &suite("pass = '^ALL TESTS PASSED'"), script);
        let (code, s) = run_json(&d);
        assert_eq!(verdict(&s, code), (Some("failed"), Some(1)), "{name}: {s}");
    }
    // A child process printing the line counts, as any process does.
    let d = workspace(
        "child",
        &suite("pass = '^ALL TESTS PASSED'"),
        "sh -c 'echo \"ALL TESTS PASSED\"'\n",
    );
    let (code, s) = run_json(&d);
    assert_eq!(verdict(&s, code), (Some("passed"), Some(0)), "{s}");
}
