//! Medium tests for ADR 0041: the exit code is the verdict. Real processes
//! and the real binary: the verdict, the shell a suite runs in and the guard
//! are decided by what the operating system reports, which a fake cannot
//! show. Each test names the dimension of the scenario matrix it covers.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-ecv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(format!("{}.home", d.display()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn prova_env(dir: &Path, args: &[&str], path: Option<&str>) -> Output {
    let mut c = Command::new(PROVA);
    c.args(args)
        .current_dir(dir)
        .env("PROVA_HOME", format!("{}.home", dir.display()));
    if let Some(p) = path {
        c.env("PATH", p);
    }
    c.output().expect("run prova")
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    prova_env(dir, args, None)
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// What each evidence source prints: real framework lines, the cases that
/// used to decide a verdict (ADR 0017). The exit code is applied after.
const EVIDENCE: &[(&str, &str)] = &[
    ("silence", ":"),
    (
        "libtest_ok",
        "echo 'running 1 test'; echo 'test a::b ... ok'; echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out'",
    ),
    (
        "libtest_failed",
        "echo 'test a::b ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'",
    ),
    (
        "libtest_zero",
        "echo 'running 0 tests'; echo 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out'",
    ),
    (
        "go_fail_line",
        "printf '%s\\n' '--- FAIL: TestA (0.00s)' 'FAIL' 'FAIL\texample.com/m\t0.01s'",
    ),
    (
        "go_no_test_files",
        "printf '?   \\texample.com/x\\t[no test files]\\n'",
    ),
    (
        "pytest_failed",
        "echo '=== 1 failed, 2 passed in 0.12s ==='",
    ),
    ("pytest_none", "echo 'no tests ran in 0.01s'"),
    ("maven_failure", "echo '[INFO] BUILD FAILURE'"),
    (
        "junit_style_count",
        "echo 'Tests run: 3, Failures: 1, Errors: 0, Skipped: 0'",
    ),
    ("error_word", "echo 'error: something went wrong'"),
];

/// The verdict the ADR gives for an exit code: (outcome, prova's exit).
fn verdict_of(exit: i32) -> (&'static str, i32) {
    match exit {
        0 => ("passed", 0),
        126 | 127 => ("errored", 4),
        _ => ("failed", 1),
    }
}

/// Generative: every evidence source against every exit code decides the
/// same verdict, which is a function of the exit code alone.
#[test]
fn the_verdict_is_a_function_of_the_exit_code_whatever_the_output_says() {
    let d = workspace("table");
    let exits = [0, 1, 2, 3, 4, 5, 100, 101, 125, 126, 127, 128, 130, 255];
    for (name, evidence) in EVIDENCE {
        for exit in exits {
            let script = format!("{evidence}; exit {exit}");
            let o = prova(&d, &["run", "--json", "--", "sh", "-c", &script]);
            let v = json(&o);
            let (outcome, code) = verdict_of(exit);
            assert_eq!(v["outcome"], outcome, "{name} exit {exit}: {v}");
            assert_eq!(o.status.code(), Some(code), "{name} exit {exit}: {v}");
            assert!(v.get("verified").is_none(), "{name} exit {exit}: {v}");
        }
    }
}

/// A signal prova did not send is a failure (the process was killed from
/// outside); the exit code a shell reports for it is 128 + signal, 137 here.
#[test]
fn a_signal_prova_did_not_send_fails() {
    let d = workspace("signal");
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "kill -9 $$"]);
    let v = json(&o);
    assert_eq!(v["outcome"], "failed", "{v}");
    assert_eq!(o.status.code(), Some(1), "{v}");
}

/// prova's own endings keep their outcomes: a kill_after is not a failure of
/// the tests (ADR 0004), whatever the process would have exited with.
#[test]
fn a_kill_prova_sends_is_not_decided_by_an_exit_code() {
    let d = workspace("killafter");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.slow]\nrun = \"sleep 30\"\nkill_after = \"1s\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "slow", "--json", "--until", "done"]);
    let v = json(&o);
    assert_ne!(v["outcome"], "passed", "{v}");
    assert_ne!(o.status.code(), Some(0), "{v}");
    assert_eq!(v["reason"], "done", "{v}");
}

/// `.. | tee`: with `bash` on PATH the suite's pipe keeps the failing exit.
#[test]
fn a_pipe_in_a_suite_command_keeps_the_failing_exit() {
    let d = workspace("pipefail");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.p]\nrun = \"echo before; false | cat; echo after\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "p", "--json"]);
    let v = json(&o);
    // `false | cat; echo after` ends with echo: the exit is the last
    // command's. The pipe itself is the failing last command here:
    assert_eq!(
        v["outcome"], "passed",
        "a `;` list ends with its last command: {v}"
    );
    std::fs::write(
        d.join("prova.toml"),
        "[suite.p]\nrun = \"echo before; false | cat\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "p", "--json"]);
    let v = json(&o);
    assert_eq!(v["outcome"], "failed", "{v}");
    assert_eq!(o.status.code(), Some(1), "{v}");
    assert!(
        !v["notes"].to_string().contains("pipes in this command"),
        "{v}"
    );
}

/// A shell dir for PATH: `sh` is a script, plus the tools the commands use.
fn shell_dir(name: &str, sh: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-ecv-shell-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("sh"), sh).unwrap();
    std::fs::set_permissions(d.join("sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    for tool in ["cat", "tee"] {
        for dir in ["/bin", "/usr/bin"] {
            let src = Path::new(dir).join(tool);
            if src.exists() {
                std::os::unix::fs::symlink(&src, d.join(tool)).unwrap();
                break;
            }
        }
    }
    d
}

fn real_bash() -> Option<&'static str> {
    ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|p| Path::new(p).exists())
}

/// No bash on PATH, `sh` accepts `set -o pipefail`: `set -o pipefail` is
/// prepended and no note is said.
#[test]
fn without_bash_a_sh_that_takes_pipefail_is_used_with_it_prepended() {
    let Some(bash) = real_bash() else { return };
    let d = workspace("sh-pipefail");
    // `sh` is bash under another name: it takes `set -o pipefail`.
    let sh = format!("#!/bin/sh\nexec {bash} \"$@\"\n");
    let bin = shell_dir("accepts", &sh);
    std::fs::write(d.join("prova.toml"), "[suite.p]\nrun = \"false | cat\"\n").unwrap();
    let o = prova_env(&d, &["run", "p", "--json"], Some(bin.to_str().unwrap()));
    let v = json(&o);
    assert_eq!(v["outcome"], "failed", "{v}");
    assert!(
        !v["notes"].to_string().contains("pipes in this command"),
        "{v}"
    );
}

/// No bash, and `sh` refuses `set -o pipefail`: the command runs as given,
/// the exit stays the last command's, and the run says pipes can hide a
/// failing exit.
#[test]
fn without_any_pipefail_the_run_says_pipes_can_hide_a_failing_exit() {
    let Some(bash) = real_bash() else { return };
    let d = workspace("sh-plain");
    // A shell that refuses `set -o pipefail`, as dash did.
    let sh = format!(
        "#!/bin/sh\ncase \"$*\" in *pipefail*) exit 2;; esac\nexec {bash} --posix \"$@\"\n"
    );
    let bin = shell_dir("refuses", &sh);
    std::fs::write(d.join("prova.toml"), "[suite.p]\nrun = \"false | cat\"\n").unwrap();
    let o = prova_env(&d, &["run", "p", "--json"], Some(bin.to_str().unwrap()));
    let v = json(&o);
    assert_eq!(v["outcome"], "passed", "the exit is cat's: {v}");
    assert!(
        v["notes"].to_string().contains(
            "pipes in this command can hide a failing exit: install bash or remove the pipe"
        ),
        "{v}"
    );
}

/// Out of scope (docs/scope.md): an argv command is not run through a
/// shell, so there is no pipefail to apply; the pipe is inside the user's
/// own `sh -c`.
#[test]
fn a_pipe_inside_an_argv_commands_own_shell_is_the_commands_own() {
    let d = workspace("argv-pipe");
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "false | cat"]);
    let v = json(&o);
    assert_eq!(v["outcome"], "passed", "{v}");
}

/// A prova.toml that still declares `pass` or `fail` is a usage error
/// (exit 2) naming the key, never silently ignored.
#[test]
fn an_old_config_with_pass_or_fail_is_a_usage_error_naming_the_key() {
    for key in ["pass", "fail"] {
        let d = workspace(&format!("removed-{key}"));
        std::fs::write(
            d.join("prova.toml"),
            format!("[suite.t]\nrun = \"true\"\n{key} = \"^ok$\"\n"),
        )
        .unwrap();
        let o = prova(&d, &["run", "t"]);
        let t = text(&o);
        assert_eq!(o.status.code(), Some(2), "{key}: {t}");
        assert!(
            t.contains(&format!("`{key}`")) && t.contains("exit code is the verdict"),
            "{key}: {t}"
        );
    }
}

/// The guard reads the suite commands from the raw file: a prova.toml prova
/// refuses (here an old `pass` key) must not let `go test` through.
#[test]
fn the_guard_still_blocks_a_suite_command_when_prova_toml_is_invalid() {
    let d = workspace("guard-invalid");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.unit]\nrun = \"make test\"\npass = \"^ok$\"\n",
    )
    .unwrap();
    // The config really is refused:
    assert_eq!(prova(&d, &["run", "unit"]).status.code(), Some(2));
    let mut child = Command::new(PROVA)
        .arg("guard")
        .current_dir(std::env::temp_dir())
        .env("PROVA_HOME", format!("{}.home", d.display()))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "make test"},
        "cwd": d,
    });
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("prova run unit"), "{}", text(&o));
}

/// Notes never change a verdict: a run whose failures were printed while the
/// command exited 0 passes and says why (the cause and the fix).
#[test]
fn failures_printed_under_exit_zero_are_a_note_with_the_cause_and_the_fix() {
    let d = workspace("note-cause");
    let o = prova(
        &d,
        &[
            "run",
            "--json",
            "--",
            "sh",
            "-c",
            "echo 'test a::b ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'; exit 0",
        ],
    );
    let v = json(&o);
    assert_eq!(v["outcome"], "passed", "{v}");
    assert_eq!(o.status.code(), Some(0), "{v}");
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("exited 0")
            && notes.contains("pipefail")
            && notes.contains("|| true")
            && notes.contains("prova adopt"),
        "{notes}"
    );
}

/// Dimension "ended by" (ADR 0041, section 1): a wait that ends while the run
/// still goes exits 5 (RUNNING), never 1. The block still shows FAILING and
/// the first failure; `next:` is the wait command.
#[test]
fn a_first_failure_wait_exits_5_while_the_run_goes_on() {
    let d = workspace("ff");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.f]\nrun = \"printf 'running 2 tests\\\\ntest a ... FAILED\\\\ntest b ... ok\\\\n'; sleep 3; exit 0\"\n[suite.g]\nrun = \"echo hi\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "f", "--until", "first-failure", "--json"]);
    let v = json(&o);
    assert_eq!(v["reason"], "failure", "{v}");
    assert_eq!(v["status"], "running", "{v}");
    assert_eq!(o.status.code(), Some(5), "{v}");
    assert_eq!(v["failures"][0]["test"], "a", "{v}");
    let id = v["run"].as_str().unwrap().to_owned();
    // Human block: FAILING, and the wait command.
    let h = prova(&d, &["run", "f", "--until", "first-failure"]);
    let t = text(&h);
    assert!(t.contains("FAILING (run still going)"), "{t}");
    assert_eq!(h.status.code(), Some(5), "{t}");
    // A batch does not take it for a final failure: it stops, with 5.
    let b = prova(&d, &["run", "f", "g", "--until", "first-failure"]);
    assert_eq!(b.status.code(), Some(5), "{}", text(&b));
    let _ = prova(&d, &["cancel", &id]);
}

/// Ended by a slow wait (the runner printed a "has been running for over 60
/// seconds" line): the run still goes on, exit 5.
#[test]
fn a_slow_wait_exits_5() {
    let d = workspace("slow");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.s]\nrun = \"printf 'running 1 test\\\\ntest x has been running for over 60 seconds\\\\n'; sleep 3\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "s", "--until", "first-failure", "--json"]);
    let v = json(&o);
    assert_eq!(v["reason"], "slow", "{v}");
    assert_eq!(o.status.code(), Some(5), "{v}");
    let _ = prova(&d, &["cancel", v["run"].as_str().unwrap()]);
}

/// Ended by a stall: prova's own liveness check on process activity
/// (ADR 0040) stays 3.
#[test]
fn a_stall_wait_stays_3() {
    let d = workspace("stall");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.z]\nrun = \"sleep 30\"\nstall_after = \"1s\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "z", "--until", "done", "--json"]);
    let v = json(&o);
    assert_eq!(v["reason"], "stall", "{v}");
    assert_eq!(o.status.code(), Some(3), "{v}");
    let _ = prova(&d, &["cancel", v["run"].as_str().unwrap()]);
}

/// Exit 141 (SIGPIPE): stays a failure, and the run names the pipe reader
/// that closed early and the fix.
#[test]
fn exit_141_names_the_closed_pipe_and_stays_a_failure() {
    let d = workspace("sigpipe");
    let o = prova(
        &d,
        &["run", "--json", "--", "sh", "-c", "echo hi; exit 141"],
    );
    let v = json(&o);
    assert_eq!(v["outcome"], "failed", "{v}");
    assert_eq!(o.status.code(), Some(1), "{v}");
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("SIGPIPE") && notes.contains("Drop the pipe"),
        "{v}"
    );
    // Any other failing exit has no such note.
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "exit 2"]);
    assert!(!json(&o)["notes"].to_string().contains("SIGPIPE"));
}

/// 126/127 keep the verdict (errored, 4) whether or not tests were seen; the
/// detail is worded by what was seen, never "no test ran" after a test ran.
#[test]
fn exit_127_after_tests_were_seen_does_not_say_no_test_ran() {
    let d = workspace("e127");
    let o = prova(
        &d,
        &[
            "run",
            "--json",
            "--",
            "sh",
            "-c",
            "echo 'running 1 test'; echo 'test a ... ok'; exit 127",
        ],
    );
    let v = json(&o);
    assert_eq!(v["outcome"], "errored", "{v}");
    assert_eq!(o.status.code(), Some(4), "{v}");
    let detail = v["detail"].as_str().unwrap();
    assert!(!detail.contains("no test ran"), "{detail}");
    assert!(detail.contains("after 1 test(s) were seen"), "{detail}");
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "exit 126"]);
    let v = json(&o);
    assert_eq!(o.status.code(), Some(4), "{v}");
    assert!(v["detail"].as_str().unwrap().contains("no test ran"), "{v}");
}

/// A host whose `sh` is bash (Arch, Fedora): the move from sh to bash shows
/// in three things scope.md names. `BASH_ENV` is sourced by the suite's
/// shell.
#[test]
fn bash_env_is_sourced_by_a_suite_shell() {
    if real_bash().is_none() {
        return;
    }
    let d = workspace("bash-env");
    std::fs::write(d.join("env.sh"), "MARK=sourced\n").unwrap();
    std::fs::write(
        d.join("prova.toml"),
        "[suite.e]\nrun = \"test \\\"$MARK\\\" = sourced\"\n",
    )
    .unwrap();
    let mut c = Command::new(PROVA);
    c.args(["run", "e", "--json"])
        .current_dir(&d)
        .env("PROVA_HOME", format!("{}.home", d.display()))
        .env("BASH_ENV", d.join("env.sh"));
    let o = c.output().unwrap();
    let v = json(&o);
    assert_eq!(v["outcome"], "passed", "BASH_ENV was not sourced: {v}");
}
