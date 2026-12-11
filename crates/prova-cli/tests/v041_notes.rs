//! Medium tests for the 0.4.1 findings of issue #176 (notes, selection, text).
//! Real processes and the real binary; captures of the real tools' output
//! live in `tests/fixtures/` (the command that made each is in the test).
//! None of these changes a verdict or an exit code (ADR 0041).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

/// A little real work first: prova does not take test results printed by a
/// command that used no CPU at all as evidence.
const WORK: &str = "b=0; while [ $b -lt 60000 ]; do b=$((b+1)); done; ";

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-v041-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(format!("{}.home", d.display()));
    std::fs::create_dir_all(&d).unwrap();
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

fn json(o: &Output) -> serde_json::Value {
    let out = String::from_utf8_lossy(&o.stdout);
    let last = out
        .lines()
        .rev()
        .find(|l| l.starts_with('{'))
        .unwrap_or("{}");
    serde_json::from_str(last).unwrap_or_else(|e| panic!("{e}: {out}"))
}

fn run_sh(dir: &Path, script: &str) -> (Option<i32>, serde_json::Value) {
    let script = format!("{WORK}{script}");
    let o = prova(dir, &["run", "--json", "--", "sh", "-c", &script]);
    (o.status.code(), json(&o))
}

/// Item 3: the "`go test` without -v" note said so about a command that had
/// `-v`, when no test matched. Captures (go 1.27, a module with one test,
/// `go test -v -run Nope ./...` and `go test -run Nope ./...`): both print
/// `ok pkg [no tests to run]`, which is a filter that matched nothing, not
/// quiet output that hid passes. A plain `ok pkg` line (go test without -v,
/// tests passed) keeps the note.
#[test]
fn go_no_tests_to_run_is_not_called_quiet_output() {
    let d = workspace("gonomatch");
    for f in ["go-v-no-tests-to-run.txt", "go-no-tests-to-run.txt"] {
        let (code, v) = run_sh(&d, &format!("cat {}", fixture(f)));
        assert_eq!(code, Some(0), "{f}: {v}");
        let notes = v["notes"].to_string();
        assert!(!notes.contains("without -v"), "{f}: {notes}");
    }
    let (code, v) = run_sh(&d, &format!("cat {}", fixture("go-quiet-pass.txt")));
    assert_eq!(code, Some(0), "{v}");
    assert!(v["notes"].to_string().contains("without -v"), "{v}");
}

/// Item 4: a libtest panic is the failing test's own output. Capture (rustc
/// 1.95, `rustc --test` of a two-test lib run directly, exit 101): the
/// panic line names the test that failed. Under exit 0 (a swallowed
/// failure) the run says the failure was reported; it must not also call
/// that same panic "an error outside any failing test".
#[test]
fn a_libtest_panic_belongs_to_its_failing_test() {
    let d = workspace("libtestpanic");
    let (code, v) = run_sh(
        &d,
        &format!("cat {}; exit 0", fixture("libtest-failing-panic.txt")),
    );
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["outcome"], "passed", "{v}");
    let all = v.to_string();
    assert!(all.contains("divides_by_zero_is_five"), "{all}");
    assert!(!all.contains("outside any failing test"), "{all}");
}
