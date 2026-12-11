//! Medium tests for ADR 0040 §6, §7 and issue #163 patterns 6 to 8: the
//! experiment views an agent reads whole (verdict first, `next:` last),
//! several experiments in one call, `exp list` filters, and the real command
//! for a guessed one. Medium: real git repositories and real workloads,
//! because the views read what the worker stored; a smaller test cannot
//! produce a decided comparison.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");

fn home_of(dir: &Path) -> PathBuf {
    PathBuf::from(format!("{}.home", dir.display()))
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    Command::new(PROVA)
        .args(args)
        .current_dir(dir)
        .env("PROVA_HOME", home_of(dir))
        .output()
        .expect("run prova")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn text(o: &Output) -> String {
    format!("{}{}", stdout(o), String::from_utf8_lossy(&o.stderr))
}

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

/// A repository whose workload sleeps `delay` seconds. Once more than six
/// trials have started, a trial waits while `<repo>.hold` exists: a test
/// holds a comparison running for as long as it needs, without racing the
/// clock.
fn repo(name: &str, delay: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-apv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let gate = d.display().to_string();
    let _ = std::fs::remove_file(format!("{gate}.count"));
    let _ = std::fs::remove_file(format!("{gate}.hold"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("delay"), delay).unwrap();
    std::fs::write(
        d.join("work.sh"),
        format!(
            "#!/bin/sh\n\
             echo x >> '{gate}.count'\n\
             if [ $(wc -l < '{gate}.count') -gt 6 ]; then while [ -f '{gate}.hold' ]; do sleep 0.05; done; fi\n\
             sleep $(cat delay)\n"
        ),
    )
    .unwrap();
    std::fs::write(d.join(".gitignore"), ".prova/\n").unwrap();
    commit(&d, "base");
    d
}

fn commit(d: &Path, msg: &str) {
    sh(
        d,
        &format!(
            "chmod +x work.sh && ( [ -d .git ] || git init -q ) && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm {msg}"
        ),
    );
}

/// `small`: five trials per arm and a tiny alpha, so the comparison cannot reach it and
/// says so in a warning.
fn new_exp(d: &Path, name: &str, hypothesis: &str, small: bool) {
    let mut args = vec![
        "exp",
        "new",
        name,
        "--hypothesis",
        hypothesis,
        "--metric",
        "wall_ms",
        "--better",
        "lower",
        "--warmup",
        "1",
    ];
    if small {
        args.extend_from_slice(&[
            "--trials",
            "5",
            "--min-trials",
            "5",
            "--max-trials",
            "5",
            "--alpha",
            "0.001",
        ]);
    } else {
        args.extend_from_slice(&["--trials", "6", "--max-trials", "10"]);
    }
    args.extend_from_slice(&["--", "./work.sh"]);
    let o = prova(d, &args);
    assert!(o.status.success(), "{}", text(&o));
}

/// `fast` is an ACCEPT (the candidate sleeps less) and `slow` a REJECT with
/// no accepted best (the candidate sleeps more); `fast` was made first.
fn two_experiments(name: &str) -> PathBuf {
    let d = repo(name, "0.4");
    new_exp(
        &d,
        "fast",
        "sleeping less beats sleeping more, and a hypothesis this long must not fill a listing line",
        false,
    );
    std::fs::write(d.join("delay"), "0.05").unwrap();
    assert!(prova(&d, &["exp", "candidate", "fast"]).status.success());
    let o = prova(&d, &["exp", "run", "fast"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    commit(&d, "faster");
    new_exp(&d, "slow", "sleeping more is slower", false);
    std::fs::write(d.join("delay"), "0.4").unwrap();
    assert!(prova(&d, &["exp", "candidate", "slow"]).status.success());
    let o = prova(&d, &["exp", "run", "slow"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    d
}

fn lines(s: &str) -> Vec<&str> {
    s.lines().filter(|l| !l.trim().is_empty()).collect()
}

/// §7: `exp status` opens with the verdict and ends with `next:`; the
/// hypothesis and the protocol come with `--verbose`, and stay in `--json`.
#[test]
fn exp_status_opens_with_the_verdict_and_ends_with_next() {
    let d = two_experiments("order");
    let o = prova(&d, &["exp", "status", "fast"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = stdout(&o);
    let l = lines(&out);
    assert!(
        l[0].starts_with("experiment fast")
            && l[0].contains("ACCEPT")
            && l[0].contains("comparison "),
        "{out}"
    );
    assert!(l.last().unwrap().starts_with("next:"), "{out}");
    assert!(
        !out.contains("hypothesis:") && !out.contains("protocol: metric"),
        "no hypothesis or protocol without --verbose:\n{out}"
    );
    assert!(
        out.find("decisions:").unwrap() < out.rfind("next:").unwrap(),
        "decisions come before next:\n{out}"
    );

    let o = prova(&d, &["exp", "status", "fast", "--verbose"]);
    let out = stdout(&o);
    assert!(out.contains("hypothesis: sleeping less beats"), "{out}");
    assert!(out.contains("protocol: metric wall_ms"), "{out}");
    assert!(lines(&out).last().unwrap().starts_with("next:"), "{out}");

    let o = prova(&d, &["exp", "status", "fast", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["hypothesis"].as_str().unwrap().contains("sleeping less"));
    assert!(v["protocol"].is_object());

    // `exp wait` of a decided comparison reports the same way.
    let o = prova(&d, &["exp", "wait", "fast"]);
    let out = stdout(&o);
    let l = lines(&out);
    assert!(
        l[0].starts_with("experiment fast") && l[0].contains("ACCEPT"),
        "{out}"
    );
    assert!(l.last().unwrap().starts_with("next:"), "{out}");
    assert!(!out.contains("hypothesis:"), "{out}");
}

/// §7: `exp status a b` prints one short block per experiment and exits with
/// the worst code; `--comparison` names one comparison, so one experiment.
#[test]
fn exp_status_of_several_experiments_is_one_short_block_each() {
    let d = two_experiments("several");
    for names in [["fast", "slow"], ["slow", "fast"]] {
        let o = prova(&d, &["exp", "status", names[0], names[1]]);
        assert_eq!(
            o.status.code(),
            Some(1),
            "REJECT is the worst:\n{}",
            text(&o)
        );
        let out = stdout(&o);
        let blocks: Vec<&str> = out.trim_end().split("\n\n").collect();
        assert_eq!(blocks.len(), 2, "{out}");
        for (block, name) in blocks.iter().zip(names) {
            let l = lines(block);
            assert!(l[0].starts_with(&format!("experiment {name}")), "{out}");
            assert!(l.last().unwrap().starts_with("next:"), "{out}");
            let base = l
                .iter()
                .filter(|x| !x.trim_start().starts_with("caveat:"))
                .count();
            assert!(base <= 5, "short block, headline to next:\n{block}");
            assert!(block.contains("wall_ms"), "the primary row:\n{block}");
        }
        assert!(
            !out.contains("metrics of") && !out.contains("decisions:"),
            "{out}"
        );
    }
    let o = prova(
        &d,
        &["exp", "status", "fast", "slow", "--comparison", "abc"],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("--comparison"), "{}", text(&o));
}

/// §7: `exp list [PATTERN] [--since D]`: newest first, one shortened line
/// each, a case-insensitive substring of the name; the same in JSON.
#[test]
fn exp_list_filters_by_pattern_and_age_and_shortens_the_hypothesis() {
    let d = two_experiments("list");
    let o = prova(&d, &["exp", "list"]);
    let out = stdout(&o);
    let l = lines(&out);
    assert_eq!(l.len(), 2, "{out}");
    assert!(
        l[0].starts_with("slow") && l[1].starts_with("fast"),
        "newest first:\n{out}"
    );
    assert!(
        l[1].contains('…') && !l[1].contains("must not fill a listing line"),
        "the long hypothesis is cut with an ellipsis:\n{out}"
    );
    assert!(
        l[0].contains("sleeping more is slower"),
        "a short one stays whole:\n{out}"
    );

    let o = prova(&d, &["exp", "list", "FAS"]);
    let out = stdout(&o);
    assert!(out.starts_with("fast") && lines(&out).len() == 1, "{out}");
    let o = prova(&d, &["exp", "list", "nothing-like-this"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        stdout(&o).contains("no experiment matches"),
        "{}",
        stdout(&o)
    );

    let o = prova(&d, &["exp", "list", "--since", "1h"]);
    assert_eq!(lines(&stdout(&o)).len(), 2, "{}", stdout(&o));
    let o = prova(&d, &["exp", "list", "--since", "1ms"]);
    assert!(
        stdout(&o).contains("no experiment matches"),
        "{}",
        stdout(&o)
    );
    let o = prova(&d, &["exp", "list", "--since", "soon"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));

    let o = prova(&d, &["exp", "list", "fast", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["experiment"], "fast");
    // The JSON keeps the whole hypothesis.
    assert!(
        v[0]["hypothesis"]
            .as_str()
            .unwrap()
            .contains("must not fill")
    );
}

/// §7: `--running` lists the experiments with a running comparison, and
/// `exp candidate` and `exp run --detach` end with `next:` after their
/// warning, all on stdout.
#[test]
fn running_filter_and_a_detached_run_that_ends_with_next() {
    let d = repo("running", "0.05");
    // Five trials per arm cannot reach an alpha of 0.001: a warning is printed.
    new_exp(&d, "e", "h", true);
    new_exp(&d, "idle", "never run", true);
    let hold = format!("{}.hold", d.display());
    std::fs::write(&hold, "").unwrap();
    std::fs::write(d.join("delay"), "0.06").unwrap();
    let o = prova(&d, &["exp", "candidate", "e"]);
    let out = stdout(&o);
    assert!(lines(&out).len() <= 3, "{out}");
    assert!(lines(&out).last().unwrap().starts_with("next:"), "{out}");

    let o = prova(&d, &["exp", "run", "e", "--detach"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = stdout(&o);
    let l = lines(&out);
    assert!(l[0].starts_with("comparison "), "the id line first:\n{out}");
    assert!(
        l.iter()
            .any(|x| x.starts_with("warning:") && x.contains("cannot be accepted")),
        "the warning is in the block, on stdout:\n{out}"
    );
    assert!(
        l.last().unwrap().starts_with("next: prova exp wait e"),
        "{out}"
    );
    assert!(l.len() <= 4, "a few lines:\n{out}");

    let o = prova(&d, &["exp", "list", "--running"]);
    let out = stdout(&o);
    assert!(
        out.starts_with("e ") && lines(&out).len() == 1,
        "only the running one:\n{out}"
    );
    let _ = std::fs::remove_file(&hold);
    let o = prova(&d, &["exp", "wait", "e", "--max-wait", "30s"]);
    assert!(
        stdout(&o).lines().next().unwrap().contains("experiment e"),
        "{}",
        text(&o)
    );
    let o = prova(&d, &["exp", "list", "--running"]);
    assert!(
        stdout(&o).contains("no experiment matches"),
        "{}",
        stdout(&o)
    );
}

/// §6: a command other tools have gets the real one, exit 2.
#[test]
fn a_guessed_command_gets_the_real_one() {
    let d = repo("guess", "0.01");
    for (guess, want) in [
        ("show", "prova status"),
        ("runs", "prova status"),
        ("report", "prova status"),
        ("list", "prova exp list"),
        ("log", "prova output"),
        ("compare", "prova diff"),
        ("results", "prova status <run>"),
        ("rerun", "prova run <suite> --select <test>"),
        ("test", "prova run <suite>"),
        ("logs", "prova output <run>"),
    ] {
        let o = prova(&d, &[guess, "last"]);
        assert_eq!(o.status.code(), Some(2), "{guess}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.starts_with(&format!("prova: error: `prova {guess}` is not a command")),
            "{guess}: {err}"
        );
        assert!(err.contains(want), "{guess}: {err}");
        assert!(o.stdout.is_empty(), "{guess}");
    }
    // The same guesses under `exp` name `prova exp status`.
    for guess in ["show", "compare"] {
        let o = prova(&d, &["exp", guess, "e"]);
        assert_eq!(o.status.code(), Some(2), "{guess}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.starts_with(&format!(
                "prova: error: `prova exp {guess}` is not a command"
            )) && err.contains("prova exp status"),
            "{guess}: {err}"
        );
    }
    // Any other unknown command keeps clap's message.
    let o = prova(&d, &["frobnicate"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o).contains("unrecognized subcommand"), "{}", text(&o));
}

/// §6: `exp candidate E HEAD` says a candidate is the working tree, and how
/// a commit is measured.
#[test]
fn a_ref_given_to_exp_candidate_says_how_to_measure_a_commit() {
    let d = repo("candref", "0.01");
    new_exp(&d, "e", "h", false);
    let o = prova(&d, &["exp", "candidate", "e", "--label", "x", "HEAD"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("working tree"), "{err}");
    assert!(err.contains("prova exp candidate e --ref HEAD"), "{err}");
    // Nothing was recorded.
    let o = prova(&d, &["exp", "status", "e"]);
    assert!(
        stdout(&o).contains("no comparison yet; next: prova exp candidate e"),
        "{}",
        stdout(&o)
    );
}

/// Review of #168: a name that is not an experiment is one error, with
/// nothing printed for the names before it.
#[test]
fn an_unknown_name_among_several_prints_nothing_and_fails() {
    let d = two_experiments("unknown");
    let o = prova(&d, &["exp", "status", "fast", "nope", "slow"]);
    // A mistake in how prova was asked (RC1 of 0.4.0): exit 2.
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(o.stdout.is_empty(), "{}", stdout(&o));
    assert!(text(&o).contains("nope"), "{}", text(&o));
    // Every missing name is said, not only the first.
    let o = prova(&d, &["exp", "status", "nope", "fast", "also-nope"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(o.stdout.is_empty(), "{}", stdout(&o));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains("nope") && err.contains("also-nope"), "{err}");
}

/// RC1 of 0.4.0: a comparison id given where an experiment name goes says
/// what it is and the command that takes it.
#[test]
fn a_comparison_id_given_as_a_name_says_how_to_use_it() {
    let d = two_experiments("cmpid");
    let o = prova(&d, &["exp", "status", "fast", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = v["comparison"]["id"].as_str().unwrap().to_owned();
    for names in [vec![id.as_str()], vec!["fast", id.as_str()]] {
        let mut args = vec!["exp", "status"];
        args.extend(names);
        let o = prova(&d, &args);
        assert_eq!(o.status.code(), Some(2), "{}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(
            err.contains(&format!(
                "{id} is a comparison id; prova exp status fast --comparison {id}"
            )),
            "{err}"
        );
    }
}

/// RC1 of 0.4.0: a guardrail that is the primary metric is a usage error.
#[test]
fn a_guardrail_that_is_the_primary_metric_is_a_usage_error() {
    let d = repo("grprimary", "0.01");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "g",
            "--hypothesis",
            "h",
            "--metric",
            "wall_ms",
            "--better",
            "lower",
            "--guardrail",
            "wall_ms:higher",
            "--",
            "./work.sh",
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        err.contains("wall_ms") && err.contains("primary metric"),
        "{err}"
    );
    // Nothing was recorded.
    let o = prova(&d, &["exp", "status", "g"]);
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
}

/// Review of #168: the hypothesis is cut by characters, not bytes.
#[test]
fn a_multibyte_hypothesis_is_cut_on_a_character_boundary() {
    let d = repo("multibyte", "0.01");
    new_exp(&d, "m", &"é".repeat(80), false);
    let o = prova(&d, &["exp", "list"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = stdout(&o);
    assert!(out.contains(&format!("{}…", "é".repeat(59))), "{out}");
    assert!(!out.contains(&"é".repeat(60)), "{out}");
}

/// Review of #168: a cancelled and a failed comparison read in the same
/// order: the state first, `next:` last, no hypothesis.
#[test]
fn a_cancelled_and_a_failed_comparison_open_with_the_state_and_end_with_next() {
    let d = repo("states", "0.05");
    new_exp(&d, "c", "to be cancelled", false);
    let hold = format!("{}.hold", d.display());
    std::fs::write(&hold, "").unwrap();
    std::fs::write(d.join("delay"), "0.06").unwrap();
    assert!(prova(&d, &["exp", "candidate", "c"]).status.success());
    let o = prova(&d, &["exp", "run", "c", "--detach"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(prova(&d, &["exp", "cancel", "c"]).status.success());
    let _ = std::fs::remove_file(&hold);
    let o = prova(&d, &["exp", "wait", "c", "--max-wait", "30s"]);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    for args in [&["exp", "status", "c"][..], &["exp", "wait", "c"][..]] {
        let o = prova(&d, args);
        let out = stdout(&o);
        let l = lines(&out);
        assert!(
            l[0].starts_with("experiment c") && l[0].contains("CANCELLED"),
            "{out}"
        );
        assert!(l.last().unwrap().starts_with("next:"), "{out}");
        assert!(!out.contains("hypothesis:"), "{out}");
    }

    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "f",
            "--hypothesis",
            "oracle fails",
            "--metric",
            "wall_ms",
            "--better",
            "lower",
            "--oracle",
            "false",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(prova(&d, &["exp", "candidate", "f"]).status.success());
    let o = prova(&d, &["exp", "run", "f"]);
    assert_eq!(o.status.code(), Some(4), "{}", text(&o));
    let o = prova(&d, &["exp", "status", "f"]);
    let out = stdout(&o);
    let l = lines(&out);
    assert!(
        l[0].starts_with("experiment f") && l[0].contains("FAILED"),
        "{out}"
    );
    assert!(l.last().unwrap().starts_with("next:"), "{out}");
    assert!(!out.contains("hypothesis:"), "{out}");
}

/// Review of #168: `exp candidate --ref` measures that commit, not the
/// working tree. The working tree is as slow as the baseline; only the
/// committed code is fast.
#[test]
fn exp_candidate_with_a_ref_measures_the_commit_not_the_working_tree() {
    let d = repo("candref-measures", "0.4");
    new_exp(&d, "e", "h", false);
    std::fs::write(d.join("delay"), "0.05").unwrap();
    commit(&d, "fast");
    std::fs::write(d.join("delay"), "0.4").unwrap();
    let o = prova(&d, &["exp", "candidate", "e", "--ref", "HEAD"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = prova(&d, &["exp", "run", "e"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "the commit is fast, the working tree is not:\n{}",
        text(&o)
    );
}

/// Review of #168: the best's line does not repeat the reason that the
/// verdict and the decision log already give.
#[test]
fn the_best_line_names_the_comparison_and_leaves_the_reason_to_the_verdict() {
    let d = two_experiments("bestline");
    let o = prova(&d, &["exp", "status", "fast"]);
    let out = stdout(&o);
    let best = out.lines().find(|l| l.starts_with("best:")).unwrap();
    assert!(
        best.starts_with("best: c1 (ACCEPT, comparison ") && best.ends_with(')') && best.len() < 60,
        "{best}"
    );
    assert_eq!(
        out.matches("wall_ms improved").count(),
        2,
        "reason and decision log:\n{out}"
    );
}
