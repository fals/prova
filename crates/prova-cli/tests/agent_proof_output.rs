//! Medium tests for ADR 0040 sections 1, 3 and 4 (issue #163): the final
//! block an agent reads whole, several suites as one intent, and runs seen
//! from the worktree they ran in. Real processes, the real binary, real git
//! worktrees: the order of the lines and the exit codes are the contract, and
//! a fake could not show a store shared by two worktrees.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-apo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(format!("{}.home", d.display()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Marker the tests own for a linked worktree: `<workspace>--wt-<n>`. A
/// checkout whose own path holds `-wt` (a worktree named `wt175`, `x-wt1`)
/// must not move every test to one home.
const WT: &str = "--wt-";

fn home_of(dir: &Path) -> String {
    // Worktrees of one repository share the home of the first checkout. Only
    // the workspace's own name (the first part under the temp dir) is read.
    let tmp = std::env::temp_dir();
    let rel = dir.strip_prefix(&tmp).unwrap_or(dir);
    let first = rel
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = first.split(WT).next().unwrap_or(&first);
    format!("{}.home", tmp.join(name).display())
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    Command::new(PROVA)
        .args(args)
        .current_dir(dir)
        .env("PROVA_HOME", home_of(dir))
        .output()
        .expect("run prova")
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn lines(o: &Output) -> Vec<String> {
    out(o).lines().map(str::to_owned).collect()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

const SUITES: &str = r#"
[suite.ok]
run = "true"
expect_tests = false

[suite.ok2]
run = "true"
expect_tests = false

[suite.bad]
run = "echo boom; exit 1"
expect_tests = false

[suite.slow]
run = "sleep 4"
expect_tests = false

[suite.hung]
run = "echo up; exec sleep 120"
expect_tests = false
stall_after = "1s"
"#;

fn with_suites(name: &str) -> PathBuf {
    let d = workspace(name);
    std::fs::write(d.join("prova.toml"), SUITES).unwrap();
    d
}

fn run_id(line: &str) -> String {
    line.split("  run ")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .unwrap_or_else(|| panic!("no run id in {line:?}"))
        .to_owned()
}

#[test]
fn a_pass_is_one_block_headline_first_next_last() {
    let d = with_suites("pass");
    let o = prova(&d, &["run", "ok", "--until", "done"]);
    assert_eq!(o.status.code(), Some(0));
    let l = lines(&o);
    // Everything on stdout is the block: nothing before the headline.
    assert!(
        l[0].starts_with("PASSED  run ") && l[0].contains("  suite ok  "),
        "{l:?}"
    );
    assert!(l[1].starts_with("command: "), "{l:?}");
    assert_eq!(l.last().unwrap(), "next: done", "{l:?}");
    assert!(
        !l.iter().any(|x| x.starts_with("output (last")),
        "a pass prints no output excerpt: {l:?}"
    );
    // Progress goes to stderr.
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("started; waiting"), "{err}");
}

#[test]
fn a_failure_shows_the_runs_output_before_the_block() {
    let d = with_suites("fail");
    let o = prova(&d, &["run", "bad", "--until", "done"]);
    assert_eq!(o.status.code(), Some(1));
    let l = lines(&o);
    assert_eq!(l[0], "output (last 1 lines):", "{l:?}");
    assert_eq!(l[1], "  | boom", "{l:?}");
    assert!(l[2].starts_with("FAILED  run "), "{l:?}");
    assert!(l[2].contains("  suite bad  "), "{l:?}");
    assert!(l.last().unwrap().starts_with("next: "), "{l:?}");
}

#[test]
fn status_of_a_run_has_the_same_block() {
    let d = with_suites("statusblock");
    prova(&d, &["run", "ok", "--until", "done"]);
    let o = prova(&d, &["status", "last"]);
    let l = lines(&o);
    assert!(l[0].starts_with("PASSED  run "), "{l:?}");
    assert!(l.last().unwrap().starts_with("next: "), "{l:?}");
}

#[test]
fn a_stall_says_no_verdict_and_next_is_the_wait_command() {
    let d = with_suites("stallhead");
    let o = prova(&d, &["run", "hung", "--until", "done", "--max-wait", "30s"]);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    let l = lines(&o);
    let head = l
        .iter()
        .find(|x| x.starts_with("STALLED"))
        .unwrap_or_else(|| panic!("{l:?}"));
    assert!(
        head.starts_with("STALLED (still running, no verdict)  run "),
        "{head}"
    );
    let id = run_id(head);
    assert!(
        l.last()
            .unwrap()
            .starts_with(&format!("next: prova wait {id} ")),
        "{l:?}"
    );
    prova(&d, &["cancel", &id]);
}

#[test]
fn several_suites_give_a_line_each_and_the_worst_exit() {
    let d = with_suites("batch");
    let o = prova(&d, &["run", "ok", "bad", "ok2", "--until", "done"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    let l = lines(&o);
    assert!(
        l[0].starts_with("FAILED  batch b-") && l[0].contains("1 of 3 suites did not pass"),
        "{l:?}"
    );
    assert!(l[1].starts_with("PASSED  suite ok  run "), "{l:?}");
    assert!(l[2].starts_with("FAILED  suite bad  run "), "{l:?}");
    assert!(l[3].starts_with("PASSED  suite ok2  run "), "{l:?}");
    // The full block only for the suite that did not pass.
    assert_eq!(
        l.iter().filter(|x| x.starts_with("command: ")).count(),
        1,
        "{l:?}"
    );
    assert!(l.iter().any(|x| x == "  | boom"), "{l:?}");
    assert!(l.last().unwrap().starts_with("next: "), "{l:?}");
}

#[test]
fn several_passing_suites_exit_zero_with_one_line_each() {
    let d = with_suites("batchpass");
    let o = prova(&d, &["run", "ok", "ok2", "--until", "done"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let l = lines(&o);
    assert_eq!(l.len(), 4, "{l:?}");
    assert!(
        l[0].starts_with("PASSED  batch b-") && l[0].contains("2 suites"),
        "{l:?}"
    );
    assert_eq!(l[3], "next: done");
}

#[test]
fn first_failure_stops_the_batch_and_names_the_rest() {
    let d = with_suites("batchff");
    let o = prova(&d, &["run", "ok", "bad", "ok2", "--until", "first-failure"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    let t = out(&o);
    assert!(t.contains("not run: ok2"), "{t}");
    // It really did not run.
    let runs = prova(&d, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&runs.stdout).unwrap();
    let suites: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["suite"].as_str().unwrap())
        .collect();
    assert!(!suites.contains(&"ok2"), "{suites:?}");
}

#[test]
fn done_moves_past_a_failure_but_a_stall_ends_the_wait() {
    let d = with_suites("batchstall");
    let o = prova(
        &d,
        &[
            "run",
            "bad",
            "hung",
            "ok2",
            "--until",
            "done",
            "--max-wait",
            "60s",
        ],
    );
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    let l = lines(&o);
    assert!(
        l.iter().any(|x| x.starts_with("FAILED  suite bad")),
        "{l:?}"
    );
    let hung = l
        .iter()
        .find(|x| x.starts_with("STALLED") && x.contains("suite hung"))
        .unwrap_or_else(|| panic!("{l:?}"));
    assert!(hung.contains("still running"), "{hung}");
    assert!(l.iter().any(|x| x == "not run: ok2"), "{l:?}");
    let batch = batch_of(&l[0]);
    // One command goes on, whatever stopped the batch (ADR 0040 section 3).
    assert_eq!(
        l.last().unwrap(),
        &format!("next: prova wait {batch}"),
        "{l:?}"
    );
    let id = run_id(hung);
    prova(&d, &["cancel", &id]);
    let w = prova(&d, &["wait", &batch, "--max-wait", "60s"]);
    let t = out(&w);
    assert!(t.contains("PASSED  suite ok2  run "), "{t}");
}

#[test]
fn a_batch_out_of_budget_is_finished_by_waiting_for_its_id() {
    let d = with_suites("batchwait");
    let o = prova(
        &d,
        &[
            "run",
            "ok",
            "slow",
            "ok2",
            "--until",
            "done",
            "--max-wait",
            "1s",
        ],
    );
    assert_eq!(o.status.code(), Some(5), "{}", out(&o));
    let l = lines(&o);
    let batch = l[0].split_whitespace().nth(2).unwrap().to_owned();
    assert!(batch.starts_with("b-"), "{l:?}");
    // A suite still running did not fail: the headline says so.
    assert!(
        l[0].contains("1 still running") && !l[0].contains("did not pass"),
        "{l:?}"
    );
    assert!(
        l.iter()
            .any(|x| x.starts_with("RUNNING  suite slow") && x.contains("still running")),
        "{l:?}"
    );
    assert!(l.iter().any(|x| x == "not run: ok2"), "{l:?}");
    assert_eq!(
        l.last().unwrap(),
        &format!("next: prova wait {batch}"),
        "{l:?}"
    );
    // One command finishes it: waits for the running suite, runs the rest.
    let w = prova(&d, &["wait", &batch, "--max-wait", "60s"]);
    assert_eq!(w.status.code(), Some(0), "{}", out(&w));
    let l = lines(&w);
    assert!(l[0].starts_with("PASSED  batch "), "{l:?}");
    for s in ["ok", "slow", "ok2"] {
        assert!(
            l.iter()
                .any(|x| x.starts_with(&format!("PASSED  suite {s}  run "))),
            "{s}: {l:?}"
        );
    }
}

/// A repository with prova.toml and a script committed.
fn repo(name: &str) -> PathBuf {
    let d = workspace(name);
    std::fs::write(
        d.join("prova.toml"),
        concat!(
            "[suite.t]\nrun = \"sh t.sh\"\n\n[suite.ok]\nrun = \"true\"\nexpect_tests = false\n\n",
            "[suite.slow]\nrun = \"sleep 4\"\nexpect_tests = false\n\n",
            "[suite.slowbad]\nrun = \"sleep 3; exit 1\"\nexpect_tests = false\n\n",
            "[suite.where]\nrun = \"pwd > where.txt\"\nexpect_tests = false\n\n",
            "[suite.hung]\nrun = \"echo up; exec sleep 120\"\nexpect_tests = false\nstall_after = \"1s\"\n",
        ),
    )
    .unwrap();
    std::fs::write(d.join(".gitignore"), "t.sh\nwhere.txt\n").unwrap();
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-qm", "c1"]);
    d
}

fn commit(d: &Path, note: &str) {
    std::fs::write(d.join(format!("{note}.txt")), note).unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", note]);
}

fn worktree(main: &Path, n: &str, at: &str) -> PathBuf {
    let w = PathBuf::from(format!("{}{WT}{n}", main.display()));
    let _ = std::fs::remove_dir_all(&w);
    git(
        main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("w{n}"),
            w.to_str().unwrap(),
            at,
        ],
    );
    w
}

const WORK: &str = "b=0; while [ $b -lt 60000 ]; do b=$((b+1)); done; ";

fn run_tests(d: &Path, tests: &[&str]) -> serde_json::Value {
    let body: String = tests
        .iter()
        .map(|t| format!("echo 'test {t} ... ok'; "))
        .collect();
    std::fs::write(d.join("t.sh"), format!("{WORK}{body}")).unwrap();
    let o = prova(d, &["run", "t", "--json"]);
    let text = out(&o);
    serde_json::from_str(text.lines().rev().find(|l| l.starts_with('{')).unwrap()).unwrap()
}

fn texts(v: &serde_json::Value, key: &str) -> String {
    v[key].to_string()
}

#[test]
fn status_lists_this_worktree_and_repo_widens_it() {
    let main = repo("scopestatus");
    let w = worktree(&main, "1", "HEAD");
    prova(&main, &["run", "ok", "--until", "done"]);
    prova(&w, &["run", "ok", "--until", "done"]);

    let suites = |o: &Output| {
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        v.as_array().unwrap().len()
    };
    assert_eq!(suites(&prova(&main, &["status", "--json"])), 1);
    assert_eq!(suites(&prova(&w, &["status", "--json"])), 1);
    assert_eq!(suites(&prova(&main, &["status", "--repo", "--json"])), 2);

    let t = out(&prova(&w, &["status"]));
    let wreal = w.canonicalize().unwrap();
    assert!(
        t.starts_with(&format!("runs in this worktree ({})", wreal.display())),
        "{t}"
    );
    assert!(t.contains("--repo"), "{t}");
    let all = out(&prova(&w, &["status", "--repo"]));
    assert!(
        all.starts_with("runs of every worktree of this repository"),
        "{all}"
    );
    // The run of the other worktree is named by its worktree.
    assert!(
        all.contains(&main.canonicalize().unwrap().display().to_string()),
        "{all}"
    );
}

#[test]
fn the_last_pass_is_the_one_of_this_worktree() {
    let main = repo("scopepass");
    let w = worktree(&main, "2", "HEAD");
    // The other worktree passes with four tests, later than ours did with
    // three: comparing with it would call `d` missing.
    run_tests(&main, &["a", "b", "c"]);
    run_tests(&w, &["a", "b", "c", "d"]);
    let again = run_tests(&main, &["a", "b", "c"]);
    assert_eq!(again["outcome"], "passed", "{again}");
    assert!(
        !texts(&again, "warnings").contains("did not run"),
        "{}",
        texts(&again, "warnings")
    );
}

#[test]
fn without_a_pass_here_an_ancestors_pass_of_another_worktree_is_used() {
    let main = repo("scopeanc");
    commit(&main, "c2");
    run_tests(&main, &["a", "b", "c"]);
    let w = worktree(&main, "3", "HEAD");
    commit(&w, "c3");
    let r = run_tests(&w, &["a"]);
    let w_ = texts(&r, "warnings");
    assert!(w_.contains("b, c"), "{w_}");
    assert!(
        texts(&r, "notes").contains("another worktree"),
        "{}",
        texts(&r, "notes")
    );
}

#[test]
fn a_pass_that_is_not_an_ancestor_is_not_compared_and_the_output_says_so() {
    let main = repo("scopenone");
    let old = git(&main, &["rev-parse", "HEAD"]);
    commit(&main, "c2");
    run_tests(&main, &["a", "b", "c"]);
    // A worktree at the older commit: the only pass is of newer code.
    let w = worktree(&main, "4", &old);
    let r = run_tests(&w, &["a"]);
    assert_eq!(r["outcome"], "passed", "{r}");
    assert!(
        !texts(&r, "warnings").contains("did not run"),
        "{}",
        texts(&r, "warnings")
    );
    assert!(
        texts(&r, "notes").contains("no passing run in this worktree"),
        "{}",
        texts(&r, "notes")
    );
}

/// `last` is the newest run of this worktree, not of whoever ran last on the
/// shared home (issue #163, pattern 3).
#[test]
fn last_is_the_newest_run_of_this_worktree() {
    let main = repo("scopelast");
    let w = worktree(&main, "5", "HEAD");
    let mine = json_run(&main);
    let theirs = json_run(&w);
    assert_ne!(mine, theirs);
    let a = prova(&main, &["status", "last"]);
    let t = out(&a);
    assert!(t.contains(&format!("run {mine}  ")), "{t}");
    let err = String::from_utf8_lossy(&a.stderr).into_owned();
    assert!(
        err.contains(&format!("run {theirs}, of another worktree")),
        "{err}"
    );
    let b = out(&prova(&w, &["wait", "last", "--until", "done"]));
    assert!(b.contains(&format!("run {theirs}  ")), "{b}");
    let c = prova(&w, &["output", "last", "--tail", "1"]);
    assert!(c.status.success());
    // A worktree with no run yet says so instead of showing another's.
    let fresh = worktree(&main, "6", "HEAD");
    let o = prova(&fresh, &["status", "last"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("no run in this worktree"), "{err}");
}

fn json_run(d: &Path) -> String {
    let o = prova(d, &["run", "ok", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["run"].as_str().unwrap().to_owned()
}

fn batch_json(d: &Path, batch: &str) -> serde_json::Value {
    let o = prova(d, &["status", batch, "--json"]);
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", out(&o)))
}

fn suite_runs(d: &Path, suite: &str) -> usize {
    let o = prova(d, &["status", "--repo", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .filter(|r| r["suite"] == suite)
        .count()
}

fn batch_of(headline: &str) -> String {
    let w: Vec<&str> = headline.split_whitespace().collect();
    let at = w.iter().position(|x| *x == "batch").unwrap();
    w[at + 1].to_owned()
}

fn batch_id(o: &Output) -> String {
    batch_of(&lines(o)[0])
}

#[test]
fn two_waiters_start_a_suite_once() {
    let d = repo("batchtwo");
    let o = prova(
        &d,
        &[
            "run",
            "ok",
            "slow",
            "where",
            "--until",
            "done",
            "--max-wait",
            "1s",
        ],
    );
    let b = batch_id(&o);
    let spawn = || {
        Command::new(PROVA)
            .args(["wait", &b, "--max-wait", "60s"])
            .current_dir(&d)
            .env("PROVA_HOME", home_of(&d))
            .output()
    };
    let (a, c) = std::thread::scope(|s| {
        let x = s.spawn(spawn);
        let y = s.spawn(spawn);
        (x.join().unwrap().unwrap(), y.join().unwrap().unwrap())
    });
    assert_eq!(a.status.code(), Some(0), "{}", out(&a));
    assert_eq!(c.status.code(), Some(0), "{}", out(&c));
    assert_eq!(suite_runs(&d, "where"), 1);
}

#[test]
fn a_batch_continues_in_the_worktree_it_started_in() {
    let main = repo("batchroot");
    let w = worktree(&main, "7", "HEAD");
    let o = prova(
        &main,
        &[
            "run",
            "ok",
            "slow",
            "where",
            "--until",
            "done",
            "--max-wait",
            "1s",
        ],
    );
    let b = batch_id(&o);
    let r = prova(&w, &["wait", &b, "--max-wait", "60s"]);
    assert_eq!(
        r.status.code(),
        Some(0),
        "{}{}",
        out(&r),
        String::from_utf8_lossy(&r.stderr)
    );
    assert!(
        main.join("where.txt").exists(),
        "ran in the batch's worktree"
    );
    assert!(!w.join("where.txt").exists(), "not in the waiter's");
    let err = String::from_utf8_lossy(&r.stderr).into_owned();
    assert!(err.contains(&format!("batch {b} belongs to")), "{err}");
}

#[test]
fn first_failure_is_honoured_when_a_batch_continues() {
    let d = repo("batchffresume");
    let o = prova(
        &d,
        &[
            "run",
            "slowbad",
            "ok",
            "--until",
            "first-failure",
            "--max-wait",
            "1s",
        ],
    );
    assert_eq!(o.status.code(), Some(5), "{}", out(&o));
    let b = batch_id(&o);
    let run = batch_json(&d, &b)["suites"][0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    // The failing suite ends before the batch is continued.
    let w = prova(&d, &["wait", &run, "--until", "done", "--max-wait", "30s"]);
    assert_eq!(w.status.code(), Some(1), "{}", out(&w));
    let r = prova(&d, &["wait", &b, "--max-wait", "30s"]);
    assert_eq!(r.status.code(), Some(1), "{}", out(&r));
    assert!(out(&r).contains("not run: ok"), "{}", out(&r));
    assert_eq!(suite_runs(&d, "ok"), 0);
}

#[test]
fn waiting_for_a_batch_with_another_until_is_a_usage_error() {
    let d = repo("batchuntil");
    let o = prova(&d, &["run", "ok", "ok", "--until", "done"]);
    let b = batch_id(&o);
    let r = prova(&d, &["wait", &b, "--until", "first-failure"]);
    assert_eq!(r.status.code(), Some(2), "{}", out(&r));
    let err = String::from_utf8_lossy(&r.stderr).into_owned();
    assert!(err.contains("keeps its own --until"), "{err}");
}

#[test]
fn no_reference_is_said_even_when_no_test_ran() {
    let main = repo("scopezero");
    let old = git(&main, &["rev-parse", "HEAD"]);
    commit(&main, "c2");
    run_tests(&main, &["a", "b", "c"]);
    let w = worktree(&main, "8", &old);
    let r = run_tests(&w, &[]);
    assert!(
        texts(&r, "notes").contains("no passing run in this worktree"),
        "{}",
        texts(&r, "notes")
    );
}

#[test]
fn a_later_pass_is_never_the_reference_of_an_earlier_run() {
    let main = repo("scopelater");
    let first = run_tests(&main, &["a", "b", "c"]);
    let w = worktree(&main, "9", "HEAD");
    let mine = run_tests(&w, &["a"]);
    // Another pass lands afterwards, in the worktree's ancestor.
    let later = run_tests(&main, &["a", "b", "c", "d"]);
    let id = mine["run"].as_str().unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&prova(&w, &["status", id, "--json"]).stdout).unwrap();
    let n = v["notes"].to_string();
    assert!(n.contains(first["run"].as_str().unwrap()), "{n}");
    assert!(!n.contains(later["run"].as_str().unwrap()), "{n}");
}

#[test]
fn a_pass_of_this_worktree_older_than_a_hundred_other_runs_is_still_found() {
    let main = repo("scopeold");
    let mine = run_tests(&main, &["a", "b", "c"]);
    let w = worktree(&main, "10", "HEAD");
    for _ in 0..101 {
        run_tests(&w, &["a", "b", "c", "d"]);
    }
    let r = run_tests(&main, &["a"]);
    let wn = texts(&r, "warnings");
    assert!(wn.contains(mine["run"].as_str().unwrap()), "{wn}");
    assert!(!wn.contains("missing or skipped): d"), "{wn}");
}

#[test]
fn status_from_a_subdirectory_sees_the_runs_of_the_worktree() {
    let main = repo("scopesub");
    prova(&main, &["run", "ok", "--until", "done"]);
    let sub = main.join("deep/er");
    std::fs::create_dir_all(&sub).unwrap();
    let o = prova(&sub, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1, "{}", out(&o));
    let o = prova(&sub, &["run", "ok", "--until", "done"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let o = prova(&main, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2, "{}", out(&o));
}

/// RC1 of 0.4.0: the `history:` line's "last green" named the run of another
/// worktree. It is chosen like the last passing run (ADR 0040 section 4):
/// a pass of this worktree, else one of an ancestor commit, else none, and
/// the line says which.
#[test]
fn the_last_green_of_the_history_line_is_of_this_worktree() {
    let main = repo("histscope");
    let w = worktree(&main, "7", "HEAD");
    let first = run_tests(&main, &["a"]);
    let theirs = run_tests(&w, &["a"]);
    assert_eq!(theirs["outcome"], "passed", "{theirs}");
    let again = run_tests(&main, &["a"]);
    assert_eq!(
        again["history"]["last_passed"]["run"], first["run"],
        "the newest pass overall is the other worktree's: {again}"
    );
    assert_eq!(again["history"]["last_passed"]["from"], "this worktree");
    let text = out(&prova(&main, &["status", again["run"].as_str().unwrap()]));
    assert!(
        text.contains(&format!(
            "last green: run {}",
            first["run"].as_str().unwrap()
        )),
        "{text}"
    );
    assert!(!text.contains("another worktree"), "{text}");
}

#[test]
fn without_a_pass_here_the_history_line_names_an_ancestors_pass_or_says_none() {
    let main = repo("histanc");
    let old = git(&main, &["rev-parse", "HEAD"]);
    commit(&main, "c2");
    let base = run_tests(&main, &["a"]);
    // A child commit in another worktree: the main pass is its ancestor.
    let w = worktree(&main, "8", "HEAD");
    commit(&w, "c3");
    let r = run_tests(&w, &["a"]);
    // The first run of this worktree has an earlier run of the suite in
    // another worktree: history is shared, "last green" is scoped.
    assert_eq!(r["history"]["last_passed"]["run"], base["run"], "{r}");
    assert_eq!(
        r["history"]["last_passed"]["from"], "ancestor commit of another worktree",
        "{r}"
    );
    let text = out(&prova(&w, &["status", r["run"].as_str().unwrap()]));
    assert!(
        text.contains("last green: run")
            && text.contains("another worktree")
            && text.contains("ancestor"),
        "{text}"
    );
    let r8_id = r["run"].clone();
    // A worktree at an older commit: the only passes are of newer code.
    let w = worktree(&main, "9", &old);
    let r = run_tests(&w, &["a"]);
    assert!(r["history"]["last_passed"].is_null(), "{r}");
    assert_eq!(r["history"]["other_worktree_pass"], r8_id, "{r}");
    let text = out(&prova(&w, &["status", r["run"].as_str().unwrap()]));
    assert!(
        text.contains("no pass in this worktree")
            && text.contains("not an ancestor of this commit"),
        "{text}"
    );
    assert!(!text.contains("last green: run"), "{text}");
}

/// RC1 of 0.4.0, amended by ADR 0041: a batch whose suites passed is PASSED
/// (the exit code is the verdict), with no "unverified" anywhere. A suite
/// that saw no test passes with a note, which is no warning: the batch stays
/// clean. A suite that passed with a warning is counted in the headline.
#[test]
fn a_batch_headline_counts_passes_with_warnings_and_never_says_unverified() {
    let d = workspace("batchunver");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.q1]\nrun = \"true\"\n\n[suite.q2]\nrun = \"true\"\n\n[suite.w]\nrun = \"b=0; while [ $b -lt 60000 ]; do b=$((b+1)); done; echo 'test calc::a ... ok'; [ -f gone ] || echo 'test calc::b ... ok'\"\n",
    )
    .unwrap();
    let o = prova(&d, &["run", "q1", "q2", "--until", "done"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let l = lines(&o);
    assert_eq!(
        l[0],
        format!(
            "PASSED  batch {}  2 suites passed",
            l[0].split_whitespace().nth(2).unwrap()
        ),
        "{l:?}"
    );
    assert!(!out(&o).contains("nverified"), "{}", out(&o));
    prova(&d, &["run", "w"]);
    std::fs::write(d.join("gone"), "").unwrap();
    let o = prova(&d, &["run", "q1", "w", "--until", "done"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let l = lines(&o);
    assert!(
        l[0].starts_with("PASSED  batch b-")
            && l[0].contains("1 passed, 1 passed with warnings")
            && !l[0].contains("nverified"),
        "{l:?}"
    );
}

/// Issue #176: a pass of another worktree at the very same commit was called
/// "an ancestor". Matrix: the other worktree's pass is at the same commit,
/// at an ancestor, or at no ancestor; the line says "the same commit" for
/// the first only.
#[test]
fn a_pass_at_the_same_commit_is_the_same_commit_not_an_ancestor() {
    let main = repo("histsame");
    let base = run_tests(&main, &["a"]);
    assert_eq!(base["outcome"], "passed", "{base}");
    let w = worktree(&main, "10", "HEAD");
    let r = run_tests(&w, &["a"]);
    assert_eq!(r["history"]["last_passed"]["run"], base["run"], "{r}");
    assert_eq!(
        r["history"]["last_passed"]["from"], "same commit of another worktree",
        "{r}"
    );
    let text = out(&prova(&w, &["status", r["run"].as_str().unwrap()]));
    assert!(
        text.contains("at the same commit") && !text.contains("ancestor"),
        "{text}"
    );
    let text = out(&prova(&w, &["status", r["run"].as_str().unwrap()]));
    assert!(!text.contains("an ancestor"), "{text}");
}
