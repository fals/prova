//! Medium tests for RC1 of 0.4.0: a suite discovers result files the same in
//! a batch as alone, and never from another checkout. Since ADR 0041 a result
//! file never decides a verdict (the exit code does), so "read" is told by the
//! run's level (`result_files`), and every run here passes: the question is
//! only whose files feed a run's per-test detail.
//!
//! The false FAIL seen on main: `prova run spec large` marked `large` FAILED
//! from `quarantine/dotnet-test-normal.trx` and `mvn.junit.xml`, corpus
//! files committed to the repository. A concurrent `git worktree add` under
//! `.claude/worktrees/` (the repository root holds its agents' worktrees)
//! wrote them fresh while the batch ran, and the search of the root reached
//! them. A batch is long, so it is hit more often than a lone run, but the
//! cause is the search, not the batch. Medium: real processes, the real
//! binary and files on disk; the discovery reads the clock and the disk.
//!
//! Cases (where a result file a run finds can come from):
//! 1. written by the run itself in its own tree: found (the point of the
//!    level; covered by `result_files.rs`);
//! 2. written during the run inside a linked git worktree under the root
//!    (another agent's checkout): not this run's, ignored;
//! 3. the same file in a plain subdirectory of the root: found (nothing
//!    excluded beyond other checkouts);
//! 4. the same file in a nested directory that has its own `prova.toml` but
//!    no `.git`: found (a monorepo's package is part of the run's tree);
//! 5. written by an earlier suite of the batch before this one started:
//!    not fresh (the snapshot taken when the run starts), as alone;
//! 6. committed files in another checkout, unchanged: not fresh, ignored;
//! 7. a submodule inside a linked worktree (the run's own tree is the
//!    worktree): searched, because its git directory has no `commondir`;
//! 8. written by a process that outlives its suite into the next one's
//!    window: out of scope (any process writing a result file in the tree
//!    during the run counts; docs/scope.md says so).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

const FAILING_JUNIT: &str = "<testsuite name=\"s\" tests=\"1\" failures=\"1\"><testcase classname=\"c\" name=\"from_elsewhere\"><failure message=\"boom\">boom</failure></testcase></testsuite>";

/// `quiet` prints a line; the others write the failing file where their
/// name says, as a concurrent process of another checkout would.
const SUITES: &str = r#"
[suite.first]
run = "mkdir -p reports && cp junit_a.xml reports/junit.xml"
expect_tests = false

[suite.quiet]
run = "echo hello"
expect_tests = false

[suite.in-worktree]
run = "mkdir -p gd/worktrees/wt wt && echo ../.. > gd/worktrees/wt/commondir && echo \"gitdir: $PWD/gd/worktrees/wt\" > wt/.git && cp junit_a.xml wt/junit.xml"
expect_tests = false

[suite.in-submodule]
run = "mkdir -p gd/worktrees/wt/modules/sub sub && echo \"gitdir: $PWD/gd/worktrees/wt/modules/sub\" > sub/.git && cp junit_a.xml sub/junit.xml"
expect_tests = false

[suite.in-subdir]
run = "mkdir -p sub && cp junit_a.xml sub/junit.xml"
expect_tests = false

[suite.in-package]
run = "mkdir -p pkg && touch pkg/prova.toml && cp junit_a.xml pkg/junit.xml"
expect_tests = false
"#;

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-brf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(format!("{}.home", d.display()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("prova.toml"), SUITES).unwrap();
    std::fs::write(d.join("junit_a.xml"), FAILING_JUNIT).unwrap();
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

fn last_json(o: &Output) -> serde_json::Value {
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    serde_json::from_str(
        out.lines()
            .rev()
            .find(|l| l.starts_with('{'))
            .unwrap_or("{}"),
    )
    .unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// What a lone run of `suite` reports: its outcome and level.
fn alone(d: &Path, suite: &str) -> (String, String) {
    let v = last_json(&prova(d, &["run", suite, "--json"]));
    (
        v["outcome"].as_str().unwrap_or("?").to_owned(),
        v["level"].as_str().unwrap_or("?").to_owned(),
    )
}

/// What `suite` reports as the second suite of a batch after `first`.
fn in_batch(d: &Path, suite: &str) -> (String, String) {
    let v = last_json(&prova(
        d,
        &["run", "first", suite, "--until", "done", "--json"],
    ));
    let s = v["suites"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["suite"] == suite))
        .unwrap_or_else(|| panic!("{v}"));
    (
        s["summary"]["outcome"].as_str().unwrap_or("?").to_owned(),
        s["summary"]["level"].as_str().unwrap_or("?").to_owned(),
    )
}

/// Cases 2 and 5: a file written in another checkout during the run is not
/// read, and an earlier suite's file is not either; alone or in a batch.
#[test]
fn another_checkouts_result_file_is_not_read_alone_or_in_a_batch() {
    let d = workspace("worktree");
    assert_eq!(alone(&d, "quiet"), ("passed".into(), "opaque".into()));
    assert_eq!(in_batch(&d, "quiet"), ("passed".into(), "opaque".into()));
    assert_eq!(
        alone(&d, "in-worktree"),
        ("passed".into(), "opaque".into()),
        "a linked worktree's file is not this run's"
    );
    let d = workspace("worktree-batch");
    assert_eq!(
        in_batch(&d, "in-worktree"),
        ("passed".into(), "opaque".into()),
        "the same in a batch"
    );
}

/// Case 6: the committed files of another checkout (a corpus capture) are
/// there before the run and unchanged: never read.
#[test]
fn an_unchanged_file_in_another_checkout_is_not_read() {
    let d = workspace("committed");
    std::fs::create_dir_all(d.join("wt/corpus")).unwrap();
    let gd = d.join("gd/worktrees/wt");
    std::fs::create_dir_all(&gd).unwrap();
    std::fs::write(gd.join("commondir"), "../..\n").unwrap();
    std::fs::write(d.join("wt/.git"), format!("gitdir: {}\n", gd.display())).unwrap();
    std::fs::write(d.join("wt/corpus/mvn.junit.xml"), FAILING_JUNIT).unwrap();
    assert_eq!(in_batch(&d, "quiet"), ("passed".into(), "opaque".into()));
}

/// Case 7 (review of #173): a submodule inside a linked worktree has a git
/// directory under `.git/worktrees/<w>/modules/`, with no `commondir`: it is
/// part of the run's tree, not another checkout.
#[test]
fn a_submodule_inside_a_linked_worktree_is_still_searched() {
    let d = workspace("submodule");
    assert_eq!(
        alone(&d, "in-submodule"),
        ("passed".into(), "result_files".into())
    );
    let d = workspace("submodule-batch");
    assert_eq!(
        in_batch(&d, "in-submodule"),
        ("passed".into(), "result_files".into())
    );
}

/// Cases 3 and 4: only another checkout is left out. A plain subdirectory
/// and a package with its own `prova.toml` are the run's tree.
#[test]
fn a_plain_subdirectory_and_a_package_are_still_searched() {
    let d = workspace("plain");
    for suite in ["in-subdir", "in-package"] {
        let (outcome, level) = alone(&d, suite);
        assert_eq!(
            (outcome.as_str(), level.as_str()),
            ("passed", "result_files"),
            "{suite} alone"
        );
    }
    let d = workspace("plain-batch");
    for suite in ["in-subdir", "in-package"] {
        let (outcome, level) = in_batch(&d, suite);
        assert_eq!(
            (outcome.as_str(), level.as_str()),
            ("passed", "result_files"),
            "{suite} in a batch"
        );
    }
}
