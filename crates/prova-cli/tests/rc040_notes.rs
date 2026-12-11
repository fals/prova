//! Medium tests for 0.4.0 release-candidate 2 (ADR 0041 notes). Real
//! processes and the real binary. The matrix: how the run ended x where the
//! evidence came from x the note text. Notes never change a verdict; their
//! words must agree with "the exit code is the verdict".

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

/// A little real work first: prova does not take test results printed by a
/// command that used no CPU at all as evidence.
const WORK: &str = "b=0; while [ $b -lt 60000 ]; do b=$((b+1)); done; ";

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-rc040-{name}-{}", std::process::id()));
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

/// Phrases that said output or counts beat or backed the exit code (ADR 0017,
/// superseded by 0041). None may be printed in any note.
const STALE: &[&str] = &["believed over", "back this pass", "backs this pass"];

fn assert_no_stale(v: &serde_json::Value) {
    let all = v.to_string();
    for s in STALE {
        assert!(!all.contains(s), "stale text {s:?}: {all}");
    }
}

/// Matrix row: exit 0, evidence = a framework summary only (no test seen).
/// The note says what was reported and that the exit code is the verdict.
#[test]
fn summary_failures_under_exit_zero_use_the_0041_wording() {
    let d = workspace("summary");
    let (code, v) = run_sh(
        &d,
        "echo 'test result: FAILED. 3 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'; exit 0",
    );
    assert_eq!(
        (v["outcome"].as_str(), code),
        (Some("passed"), Some(0)),
        "{v}"
    );
    assert_no_stale(&v);
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("exited 0") && notes.contains("pipefail") && notes.contains("|| true"),
        "{notes}"
    );
}

/// Matrix row: exit 0, evidence = counts without individual tests (quiet
/// output). The note does not say counts back the pass.
#[test]
fn quiet_counts_under_exit_zero_do_not_claim_to_back_the_pass() {
    let d = workspace("quiet");
    let (code, v) = run_sh(
        &d,
        "echo 'test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'",
    );
    assert_eq!(
        (v["outcome"].as_str(), code),
        (Some("passed"), Some(0)),
        "{v}"
    );
    assert_no_stale(&v);
}

/// Matrix row: exit 0, evidence = go packages ok without tests shown.
#[test]
fn go_package_lines_under_exit_zero_do_not_claim_to_back_the_pass() {
    let d = workspace("gopkg");
    let (code, v) = run_sh(
        &d,
        "printf 'ok  \\texample.com/calc\\t0.01s\\n?   \\texample.com/calc/cmd/x\\t[no test files]\\n'",
    );
    assert_eq!(code, Some(0), "{v}");
    assert_no_stale(&v);
    assert!(v["notes"].to_string().contains("exit code"), "{v}");
}

const JUNIT_FAIL: &str = "<testsuite name=\"s\" tests=\"1\" failures=\"1\"><testcase classname=\"s\" name=\"bad\" time=\"0.01\"><failure message=\"boom\">trace</failure></testcase></testsuite>";

/// Matrix row: exit 0, evidence = a failure in a result file. The note names
/// the file, not "the output".
#[test]
fn a_failure_in_a_result_file_names_the_file_not_the_output() {
    let d = workspace("file");
    let (code, v) = run_sh(
        &d,
        &format!("cat > report.xml <<'XML'\n{JUNIT_FAIL}\nXML\nexit 0"),
    );
    assert_eq!(
        (v["outcome"].as_str(), code),
        (Some("passed"), Some(0)),
        "{v}"
    );
    let notes = v["notes"].to_string();
    assert!(notes.contains("in a result file (report.xml)"), "{notes}");
    assert!(!notes.contains("in the output"), "{notes}");
}

/// Matrix row: exit 0, evidence = a failure printed in the output.
#[test]
fn a_failure_in_the_output_names_the_output() {
    let d = workspace("out");
    let (code, v) = run_sh(
        &d,
        "echo 'test a::b ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'; exit 0",
    );
    assert_eq!(code, Some(0), "{v}");
    let notes = v["notes"].to_string();
    assert!(notes.contains("in the output"), "{notes}");
    assert!(!notes.contains("result file"), "{notes}");
}

/// Matrix row: ended by a signal prova did not send. The run names the
/// signal, and for SIGPIPE (13) the note about the closed pipe too.
#[test]
fn a_signal_is_named_and_sigpipe_gets_the_pipe_note() {
    let d = workspace("sig");
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "kill -PIPE $$"]);
    let v = json(&o);
    assert_eq!(v["outcome"], "failed", "{v}");
    let all = v.to_string();
    assert!(all.contains("terminated by signal 13 (SIGPIPE)"), "{all}");
    assert!(
        v["notes"].to_string().contains("Drop the pipe"),
        "{}",
        v["notes"]
    );
    // Another signal is named, and has no pipe note.
    let o = prova(&d, &["run", "--json", "--", "sh", "-c", "kill -KILL $$"]);
    let v = json(&o);
    assert!(
        v.to_string().contains("terminated by signal 9 (SIGKILL)"),
        "{v}"
    );
    assert!(!v["notes"].to_string().contains("Drop the pipe"), "{v}");
}

/// Matrix row: JSON of `adopt --verify` has no `verified` (it checked the
/// select template, nothing about a verdict).
#[test]
fn adopt_verify_json_says_select_checked() {
    let d = workspace("verify");
    std::fs::write(d.join("t.sh"), format!("{WORK}echo 'test a::b ... ok'\n")).unwrap();
    std::fs::write(
        d.join("prova.toml"),
        "[suite.default]\nrun = \"sh t.sh\"\nselect = \"sh t.sh {filter}\"\n",
    )
    .unwrap();
    let o = prova(
        &d,
        &["adopt", "--verify", "default", "--filter", "a::b", "--json"],
    );
    let s = String::from_utf8_lossy(&o.stdout).to_string();
    let j: serde_json::Value =
        serde_json::from_str(s.trim()).unwrap_or_else(|e| panic!("{e}: {s}"));
    assert!(j.get("verified").is_none(), "{j}");
    assert!(j.get("select_checked").is_some(), "{j}");
}

/// Class check: no source, skill or doc (ADRs are history) says output,
/// counts or a summary beat or back the exit code.
#[test]
fn no_text_in_the_repo_says_output_beats_the_exit_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "crates/prova-adapters/src",
        "crates/prova-core/src",
        "crates/prova-cli/src",
        "skills",
        "docs",
    ] {
        collect(&root.join(dir), &mut files);
    }
    for f in ["llms.txt", "README.md"] {
        files.push(root.join(f));
    }
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().to_string();
        if rel.starts_with("docs/adr/") || rel.starts_with("docs/research/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        for s in ["believed over", "back this pass", "backs this pass"] {
            assert!(!text.contains(s), "{rel} says {s:?}");
        }
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}
