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

// ------------------------------------------------------------ experiments

fn sh(dir: &Path, script: &str) {
    assert!(
        Command::new("sh")
            .args(["-c", script])
            .current_dir(dir)
            .status()
            .unwrap()
            .success(),
        "{script}"
    );
}

/// A repo whose workload prints `score` = 100 x `note` plus a little
/// jitter, so a candidate that changes `note` moves the metric.
fn repo(name: &str) -> PathBuf {
    let d = workspace(name);
    std::fs::write(
        d.join("work.sh"),
        "#!/bin/sh\necho \"{\\\"metric\\\":\\\"score\\\",\\\"value\\\":$(( $(cat note) * 100 + $$ % 7 ))}\"\n",
    )
    .unwrap();
    std::fs::write(d.join("note"), "1").unwrap();
    std::fs::write(d.join(".gitignore"), ".prova/\n").unwrap();
    sh(
        &d,
        "chmod +x work.sh && git init -q && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm base",
    );
    d
}

fn compare(d: &Path, name: &str, note: &str) -> serde_json::Value {
    let o = prova(
        d,
        &[
            "exp",
            "new",
            name,
            "--hypothesis",
            "h",
            "--warmup",
            "0",
            "--metric",
            "score",
            "--better",
            "lower",
            "--trials",
            "6",
            "--min-trials",
            "6",
            "--max-trials",
            "6",
            "--min-effect",
            "10%",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::write(d.join("note"), note).unwrap();
    let c = prova(d, &["exp", "candidate", name]);
    assert!(c.status.success(), "{}", String::from_utf8_lossy(&c.stderr));
    json(&prova(d, &["exp", "run", name, "--json"]))
}

fn caveats(r: &serde_json::Value) -> String {
    r["comparison"]["result"]["caveats"].to_string()
}

/// Item 5: two experiments on one baseline and metric: A ACCEPT (ran first),
/// B REJECT (ran second). The lucky-ACCEPT caveat is about an ACCEPT among
/// several tries: it belongs on A, which learns of B when it is read, and
/// not on B's REJECT. Matrix: verdict (accept, reject) x order (first,
/// later) x where it is read (the run's own output, status, status of both).
#[test]
fn the_lucky_accept_caveat_is_on_the_accept_not_the_reject() {
    let d = repo("lucky");
    let a = compare(&d, "a", "0");
    assert_eq!(a["comparison"]["verdict"], "accept", "{a}");
    // Alone on its baseline: no caveat yet.
    assert!(!caveats(&a).contains("lucky ACCEPT"), "{a}");
    sh(&d, "git checkout -q -- note");
    let b = compare(&d, "b", "5");
    assert_eq!(b["comparison"]["verdict"], "reject", "{b}");
    assert!(
        !caveats(&b).contains("lucky ACCEPT"),
        "REJECT has none: {b}"
    );
    // A, read now, knows of B.
    let a = json(&prova(&d, &["exp", "status", "a", "--json"]));
    assert!(caveats(&a).contains("1 other experiment(s)"), "{a}");
    assert!(caveats(&a).contains("lucky ACCEPT"), "{a}");
    let b = json(&prova(&d, &["exp", "status", "b", "--json"]));
    assert!(!caveats(&b).contains("lucky ACCEPT"), "{b}");
    // The multi-experiment view says it once, in A's block.
    let both = prova(&d, &["exp", "status", "a", "b"]);
    let text = String::from_utf8_lossy(&both.stdout).into_owned();
    assert_eq!(text.matches("lucky ACCEPT").count(), 1, "{text}");
    let first_block_end = text
        .find("\nREJECT")
        .or_else(|| text.find("\nexperiment b"))
        .expect("b's block starts after a's");
    assert!(
        text.find("lucky ACCEPT").unwrap() < first_block_end,
        "{text}"
    );
}

// ------------------------------------------------------------------ guard

fn guard(d: &Path, command: &str) -> Output {
    use std::io::Write as _;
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
        "tool_input": {"command": command},
        "cwd": d,
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Item 7: matrix, prova.toml state x command. A prova.toml that is not
/// TOML is scanned line by line for its suites' `run` commands (the one
/// file that names them must not be the way around the guard): the raw
/// command is blocked, and one stderr line says the file does not parse,
/// with the line of the error. What needs no suite (prova's output piped, a read of the
/// store) is blocked whatever the file says; a valid file that prova refuses
/// (an old key) still names its suites and blocks.
#[test]
fn the_guard_says_when_prova_toml_does_not_parse() {
    let d = workspace("guard-unparsable");
    let toml = d.join("prova.toml");

    // Not TOML (line 3 is the broken one).
    std::fs::write(
        &toml,
        "[suite.unit]\nrun = \"make test\"\nthis is not toml\n",
    )
    .unwrap();
    let o = guard(&d, "make test");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(
        o.status.code(),
        Some(2),
        "a raw suite command is blocked: {err}"
    );
    assert!(err.contains("prova run unit"), "{err}");
    assert!(
        err.contains("prova.toml does not parse") && err.contains("line 3"),
        "{err}"
    );
    // The warning is one line of its own, printed also when nothing blocks.
    let o = guard(&d, "ls");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert_eq!(err.trim().lines().count(), 1, "one line: {err}");
    assert!(err.contains("line 3"), "{err}");
    // Suite-free rules still hold.
    let o = guard(&d, "prova status | grep passed");
    assert_eq!(
        o.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // Valid TOML that prova refuses: blocks, says nothing of parsing.
    std::fs::write(
        &toml,
        "[suite.unit]\nrun = \"make test\"\npass = \"^ok$\"\n",
    )
    .unwrap();
    let o = guard(&d, "make test");
    assert_eq!(o.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("does not parse"));

    // Valid and fine: an unrelated command passes in silence.
    std::fs::write(&toml, "[suite.unit]\nrun = \"make test\"\n").unwrap();
    let o = guard(&d, "ls");
    assert_eq!(o.status.code(), Some(0));
    assert!(
        o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // No prova.toml at all: nothing to warn about.
    std::fs::remove_file(&toml).unwrap();
    let o = guard(&d, "make test");
    assert_eq!(o.status.code(), Some(0));
    assert!(
        o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// Item 9: `prova --help` says what `prova init` installs and where.
#[test]
fn help_says_init_installs_the_agent_skills_and_where() {
    let d = workspace("help");
    let o = prova(&d, &["--help"]);
    let help = String::from_utf8_lossy(&o.stdout).into_owned();
    let line = help
        .lines()
        .find(|l| l.trim_start().starts_with("init "))
        .unwrap_or_else(|| panic!("no init line: {help}"));
    assert!(
        line.contains("Agent Skills") && line.contains(".agents/skills"),
        "{line}"
    );
    let o = prova(&d, &["init", "--help"]);
    let h = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        h.contains(".claude/skills") && h.contains("AGENTS.md"),
        "{h}"
    );
}

/// Item 8: at a first failure `next:` offers three choices; the skill teaches
/// all three with the real line. The run here is real: a test that fails
/// first and a command that goes on; the skill must quote the same words
/// the block prints.
#[test]
fn the_test_skill_teaches_the_three_choices_of_a_first_failure() {
    let d = workspace("firstfailure");
    let o = prova(
        &d,
        &[
            "run",
            "--until",
            "first-failure",
            "--",
            "sh",
            "-c",
            &format!(
                "{WORK}echo 'test calc::a ... FAILED'; echo 'failures:'; echo '    calc::a'; sleep 5"
            ),
        ],
    );
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    let next = text.lines().last().unwrap();
    assert!(
        next.starts_with("next: fix and rerun, or `prova cancel ")
            && next.contains("` to keep watching")
            && next.contains("--after "),
        "{text}"
    );
    // Stop the sleeping run.
    let words: Vec<&str> = text.split_whitespace().collect();
    let run = words
        .windows(2)
        .find(|w| w[0] == "run")
        .map(|w| w[1].to_owned())
        .expect("the block names its run");
    assert!(
        run.len() == 8 && run.chars().all(|c| c.is_ascii_hexdigit()),
        "run id: {run}"
    );
    prova(&d, &["cancel", &run]);
    let skill = std::fs::read_to_string(format!(
        "{}/../../skills/prova-test/SKILL.md",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    assert!(
        skill.contains("next: fix and rerun, or `prova cancel ")
            && skill.contains("` to keep watching")
            && skill.contains("`prova wait <run> --after N`"),
        "the skill quotes the real line and explains --after N"
    );
}

/// Item 10: a PASSED headline beside "N failed" read as a contradiction. The
/// verdict and the exit code stay (ADR 0041); the headline carries a hint.
/// Matrix, how it ended x what was reported: exit 0 with no failure reported
/// stays a plain PASSED; exit 0 with one or several failures reported (in
/// the output, or only in a framework summary) says how many and points at
/// the note; any other exit is FAILED, without the hint.
#[test]
fn a_passed_headline_with_failures_reported_carries_a_hint() {
    let d = workspace("headline");
    let head = |script: &str| -> (Option<i32>, String) {
        let o = prova(&d, &["run", "--", "sh", "-c", &format!("{WORK}{script}")]);
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        let first = text
            .lines()
            .find(|l| l.contains("  run "))
            .unwrap_or("")
            .to_owned();
        (o.status.code(), first)
    };
    let (code, h) = head("echo 'test a::ok ... ok'");
    assert_eq!(code, Some(0));
    assert!(h.starts_with("PASSED  run "), "plain: {h}");
    let (code, h) = head("echo 'test a::b ... FAILED'; echo 'test a::c ... ok'; exit 0");
    assert_eq!(code, Some(0), "{h}");
    assert!(
        h.starts_with("PASSED (exit 0; 1 failure reported: see note)  run "),
        "{h}"
    );
    let (code, h) = head("echo 'test a::b ... FAILED'; echo 'test a::c ... FAILED'; exit 0");
    assert_eq!(code, Some(0), "{h}");
    assert!(
        h.starts_with("PASSED (exit 0; 2 failures reported: see note)  run "),
        "{h}"
    );
    // Only a framework summary says it.
    let (code, h) = head(
        "echo 'test result: FAILED. 3 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'; exit 0",
    );
    assert_eq!(code, Some(0), "{h}");
    assert!(
        h.starts_with("PASSED (exit 0; 2 failures reported: see note)  run "),
        "{h}"
    );
    let (code, h) = head("echo 'test a::b ... FAILED'; exit 1");
    assert_eq!(code, Some(1), "{h}");
    assert!(h.starts_with("FAILED  run "), "{h}");
}

/// Item 3 of the review: an empty or blank `--select` is a usage error (exit
/// 2), whatever the framework: `-k ""` would run every test.
#[test]
fn an_empty_or_blank_selection_is_a_usage_error() {
    let d = workspace("blanksel");
    std::fs::write(
        d.join("prova.toml"),
        "[suite.unit]\nrun = \"true\"\nselect = \"python3 -m pytest -k {filter}\"\n",
    )
    .unwrap();
    for sel in ["", " ", "\t"] {
        let o = prova(&d, &["run", "unit", "--select", sel]);
        assert_eq!(
            o.status.code(),
            Some(2),
            "{sel:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }
}
