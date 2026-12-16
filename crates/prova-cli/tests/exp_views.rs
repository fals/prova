//! Medium tests for the experiment views (ADR 0039, issue #147): every
//! metric in `exp status`, `exp trials`, `exp list` and a short `exp wait`
//! while a comparison runs. Medium: real git worktrees and real workloads,
//! because the views read what the worker stored.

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

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(o)))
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

/// A repository whose workload sleeps `delay` seconds and prints a guardrail
/// (`mem_kb`), a secondary metric in bytes (file `bytes`) and a count that
/// starts at 0 (file `allocs`). Once more than six trials have started, a
/// trial waits while `<repo>.hold` exists: a test holds the comparison
/// running for as long as it needs, without racing the clock.
fn repo(name: &str, delay: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-expv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let gate = format!("{}", d.display());
    let _ = std::fs::remove_file(format!("{gate}.count"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("delay"), delay).unwrap();
    std::fs::write(d.join("bytes"), "14800000000").unwrap();
    std::fs::write(d.join("allocs"), "0").unwrap();
    std::fs::write(d.join("mem"), "1").unwrap();
    std::fs::write(
        d.join("work.sh"),
        format!(
            "#!/bin/sh\n\
             echo x >> '{gate}.count'\n\
             if [ $(wc -l < '{gate}.count') -gt 6 ]; then while [ -f '{gate}.hold' ]; do sleep 0.05; done; fi\n\
             sleep $(cat delay)\n\
             [ \"$(cat mem)\" = 1 ] && echo '{{\"metric\":\"mem_kb\",\"value\":100}}'\n\
             [ \"$(cat mem)\" = 2 ] && echo '{{\"metric\":\"mem_kb\",\"value\":190}}' && echo '{{\"metric\":\"mem_kb\",\"value\":10}}'\n\
             [ \"$(cat mem)\" = 3 ] && echo '{{\"metric\":\"mem_kb\",\"value\":100,\"unit\":\"MB\"}}'\n\
             [ \"$(cat mem)\" = 6 ] && echo '{{\"metric\":\"mem_kb\",\"value\":100,\"unit\":\"ops/s\"}}'\n\
             [ \"$(cat mem)\" = 5 ] && echo '{{\"metric\":\"mem_kb\",\"value\":100,\"unit\":\"MB\"}}' && echo '{{\"metric\":\"mem_kb\",\"value\":0.1,\"unit\":\"GB\"}}'\n\
             [ \"$(cat mem)\" = 7 ] && echo '{{\"metric\":\"mem_kb\",\"value\":300}}'\n\
             [ \"$(cat mem)\" = 4 ] && echo \"{{\\\"metric\\\":\\\"mem_kb\\\",\\\"value\\\":$((100 + 100 * ($(wc -l < '{gate}.count') % 2)))}}\"\n\
             echo \"{{\\\"metric\\\":\\\"transfer_bytes\\\",\\\"value\\\":$(cat bytes),\\\"unit\\\":\\\"bytes\\\"}}\"\n\
             echo \"{{\\\"metric\\\":\\\"allocs\\\",\\\"value\\\":$(cat allocs)}}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(d.join(".gitignore"), ".prova/\n").unwrap();
    sh(
        &d,
        "chmod +x work.sh && git init -q && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm base",
    );
    d
}

fn new_exp(d: &Path, trials: &str) {
    let o = prova(
        d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--trials",
            trials,
            "--max-trials",
            "10",
            "--warmup",
            "1",
            "--guardrail",
            "mem_kb:lower",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
}

/// The line of `out` that starts (after indentation) with `metric`.
fn row<'a>(out: &'a str, metric: &str) -> &'a str {
    out.lines()
        .find(|l| l.trim_start().starts_with(&format!("{metric} ")))
        .unwrap_or_else(|| panic!("no row for {metric}:\n{out}"))
}

/// #147 §2, §3, §1, §4: a decided comparison shows every metric with its
/// role, medians and test; `exp trials` lists the trials and polls with
/// `--since`; `exp list` gives the verdict.
#[test]
fn a_decided_comparison_shows_every_metric_its_trials_and_its_verdict() {
    let d = repo("decided", "0.4");
    new_exp(&d, "6");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("bytes"), "2200000000").unwrap();
    std::fs::write(d.join("allocs"), "1").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));

    let o = prova(&d, &["exp", "status", "e"]);
    let out = text(&o);
    let bytes = row(&out, "transfer_bytes");
    for want in [
        "secondary",
        "14.80 GB",
        "2.20 GB",
        "-85.1%",
        "not in the verdict",
    ] {
        assert!(bytes.contains(want), "{want:?} in {bytes:?}:\n{out}");
    }
    assert!(row(&out, "wall_ms").contains("primary"), "{out}");
    assert!(row(&out, "wall_ms").contains("p="), "{out}");
    // The table's change says which way is better (cold agent, #147), and
    // the verdict gives the same change with the same sign and the unit
    // (RC 0.3.8 cold agent: "+97.5%, positive = better" over "-97.5% better").
    let wall = row(&out, "wall_ms");
    assert!(wall.contains("better"), "{out}");
    // The change column is the change of the medians beside it; the test
    // column carries the test's estimate and interval, which the verdict
    // gives (RC 0.3.8 candidate 2: an estimate of +1.5% stood beside
    // medians 3.770 s -> 4.520 s under "change").
    let pcts: Vec<&str> = wall
        .split_whitespace()
        .filter(|w| w.ends_with('%'))
        .collect();
    let s0 = json(&prova(&d, &["exp", "status", "e", "--json"]));
    let m0 = &s0["comparison"]["metrics"][0];
    let medians = (m0["candidate_median"].as_f64().unwrap()
        - m0["baseline_median"].as_f64().unwrap())
        / m0["baseline_median"].as_f64().unwrap();
    let num = |w: &str| w.trim_end_matches('%').parse::<f64>().unwrap();
    assert!(
        (num(pcts[0]) - medians * 100.0).abs() < 0.06,
        "the change of medians: {wall}"
    );
    let est = m0["test"]["estimate"].as_f64().unwrap();
    assert!(
        (num(pcts[1]) - est * 100.0).abs() < 0.06,
        "the estimate in the test column: {wall}"
    );
    let change = pcts[1];
    let reason = out
        .lines()
        .find(|l| l.starts_with("reason:"))
        .unwrap_or_else(|| panic!("no reason:\n{out}"));
    assert!(
        reason.contains(&format!("improved: estimate {change}")),
        "{change} in {reason}"
    );
    assert!(reason.contains(" ms -> "), "medians in ms: {reason}");
    assert!(!reason.contains("positive = better"), "{reason}");
    // No relative change of a zero baseline: the difference instead.
    let allocs = row(&out, "allocs");
    assert!(allocs.contains("+1 from 0"), "{allocs}:\n{out}");
    assert!(
        !allocs.contains('['),
        "no interval of a relative change: {out}"
    );
    assert!(row(&out, "mem_kb").contains("guardrail"), "{out}");
    assert!(out.contains("left out: 2 warmup, 0 failed"), "{out}");
    assert!(
        !out.contains("descriptive"),
        "a decided comparison is tested: {out}"
    );

    let s = json(&prova(&d, &["exp", "status", "e", "--json"]));
    assert_eq!(s["schema"], "prova.exp-status.v1", "{s}");
    let metrics = s["comparison"]["metrics"].as_array().unwrap();
    let names: Vec<_> = metrics
        .iter()
        .map(|m| m["metric"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["wall_ms", "mem_kb", "allocs", "transfer_bytes"],
        "{s}"
    );
    let a = &metrics[2];
    assert!(a["change"].is_null(), "{s}");
    assert_eq!(a["difference"], 1.0, "{s}");
    assert!(a["test"]["change_ci"].is_null(), "{s}");
    let m = &metrics[3];
    assert_eq!(m["role"], "secondary", "{s}");
    assert_eq!(m["unit"], "bytes", "{s}");
    assert_eq!(m["n_baseline"], 6, "{s}");
    assert_eq!(m["baseline_median"], 14_800_000_000.0, "{s}");
    assert_eq!(m["candidate_median"], 2_200_000_000.0, "{s}");
    assert_eq!(m["test"]["in_verdict"], false, "{s}");
    assert!(m["test"]["p"].is_number(), "{s}");
    let p = &metrics[0];
    assert_eq!(p["role"], "primary", "{s}");
    // The test's estimate lies inside its interval, both with the sign of
    // the change of medians.
    let (c, ci) = (
        p["test"]["estimate"].as_f64().unwrap(),
        &p["test"]["change_ci"],
    );
    let (lo, hi) = (ci[0].as_f64().unwrap(), ci[1].as_f64().unwrap());
    assert!(c < 0.0 && lo <= c && c <= hi, "{c} in [{lo}, {hi}]: {s}");
    assert!(p["change"].as_f64().unwrap() < 0.0, "{s}");
    assert_eq!(p["test"]["in_verdict"], true, "{s}");
    assert!(p["test"]["p_adjusted"].is_number(), "{s}");
    assert_eq!(
        s["comparison"]["left_out"],
        serde_json::json!({"warmup": 2, "failed": 0}),
        "{s}"
    );
    // The fields readers had before stay.
    assert_eq!(s["comparison"]["verdict"], "accept", "{s}");
    assert_eq!(s["decisions"][0]["decision"], "keep", "{s}");

    // `exp trials`: one row per trial, metric columns, `--since`.
    let o = prova(&d, &["exp", "trials", "e"]);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    // The comparison is named, and the arms by their names (RC 0.3.8
    // candidate 3: trial numbers restart with each comparison).
    let id = s["comparison"]["id"].as_str().unwrap().to_owned();
    assert!(
        out.starts_with(&format!(
            "trials of comparison {id}: c1 vs baseline, decided"
        )),
        "{out}"
    );
    let header = out.lines().nth(1).unwrap();
    for col in ["seq", "arm", "state", "wall_ms", "mem_kb"] {
        assert!(header.contains(col), "{col}: {out}");
    }
    assert!(out.contains("warmup"), "warmups are listed, marked: {out}");
    assert!(
        out.lines()
            .any(|l| l.split_whitespace().nth(1) == Some("c1")),
        "the candidate's arm by its name: {out}"
    );
    let ended = text(&prova(&d, &["exp", "trials", "e", "--since", "99"]));
    assert!(
        ended.contains("no trials after 99: the comparison has ended"),
        "{ended}"
    );
    let all = json(&prova(&d, &["exp", "trials", "e", "--json"]));
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 14, "6 + 6 trials and 2 warmups: {all:?}");
    assert!(all[0]["samples"].is_array() && all[0]["arm"].is_string());
    let since = json(&prova(
        &d,
        &["exp", "trials", "e", "--since", "10", "--json"],
    ));
    let seqs: Vec<_> = since
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["seq"].as_u64().unwrap())
        .collect();
    assert!(!seqs.is_empty() && seqs.iter().all(|s| *s > 10), "{since}");
    let o = prova(&d, &["exp", "trials", "e", "--metrics", "transfer_bytes"]);
    let out = text(&o);
    assert!(
        out.lines().nth(1).unwrap().contains("transfer_bytes"),
        "{out}"
    );
    assert!(out.contains("2.20 GB"), "{out}");
    assert!(
        out.contains("other metrics (--metrics a,b picks the columns): wall_ms, mem_kb, allocs"),
        "{out}"
    );
    let out = text(&prova(&d, &["exp", "trials", "e"]));
    assert!(
        out.contains("allocs, transfer_bytes"),
        "the rest is named: {out}"
    );
    let o = prova(&d, &["exp", "trials", "e", "--metrics", "nope"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(
        text(&o).contains("transfer_bytes"),
        "names the known metrics"
    );

    // `exp list`: the latest verdict per experiment.
    let o = prova(&d, &["exp", "list"]);
    let out = text(&o);
    let line = out
        .lines()
        .find(|l| l.starts_with("e "))
        .unwrap_or_else(|| panic!("{out}"));
    for want in [
        "best=c1",
        "ACCEPT",
        "c1 vs baseline",
        "wall_ms median change",
    ] {
        assert!(line.contains(want), "{want:?}: {out}");
    }
    // Decided, nothing failed: no mark (#153).
    for not in ["descriptive", "failed"] {
        assert!(!line.contains(not), "{not:?}: {out}");
    }
    let l = json(&prova(&d, &["exp", "list", "--json"]));
    assert_eq!(l[0]["experiment"], "e", "{l}");
    assert_eq!(l[0]["best"], "c1", "{l}");
    assert_eq!(l[0]["latest"]["verdict"], "accept", "{l}");
    assert!(l[0]["latest"]["change"].as_f64().unwrap() < -0.5, "{l}");
}

/// Releases a held comparison and cancels it, also when an assertion fails.
struct Held(PathBuf);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(format!("{}.hold", self.0.display()));
        let _ = prova(&self.0, &["exp", "cancel", "e"]);
    }
}

/// #147 §5, §6, ADR 0039 §2: a running or cancelled comparison shows what
/// it has measured, descriptive only (no p before the verdict); `exp wait`
/// is short while the comparison runs; `exp trials --since` keeps its
/// cursor when nothing is new. The comparison is held at its seventh trial,
/// so "still running" does not depend on the machine's speed.
#[test]
fn a_comparison_without_a_verdict_shows_medians_and_no_test() {
    let d = repo("running", "0.01");
    new_exp(&d, "10");
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let hold = PathBuf::from(format!("{}.hold", d.display()));
    std::fs::write(&hold, "").unwrap();
    let held = Held(d.clone());
    assert!(prova(&d, &["exp", "run", "e", "--detach"]).status.success());
    // Six trials done (2 warmups, 2 scored per arm), the seventh held.
    let count = PathBuf::from(format!("{}.count", d.display()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::fs::read_to_string(&count).map_or(0, |c| c.lines().count()) < 7 {
        assert!(std::time::Instant::now() < deadline, "trials never started");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let o = prova(&d, &["exp", "wait", "e", "--max-wait", "1s"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(5), "{out}");
    assert!(out.starts_with("RUNNING  c1 vs baseline"), "{out}");
    assert!(out.contains("next: prova exp wait e"), "{out}");
    assert!(out.lines().count() <= 3, "short while running: {out}");

    let s = json(&prova(&d, &["exp", "status", "e", "--json"]));
    assert_eq!(s["comparison"]["status"], "running", "{s}");
    let wall = &s["comparison"]["metrics"][0];
    assert_eq!(wall["metric"], "wall_ms", "{s}");
    assert_eq!(wall["n_baseline"], 2, "{s}");
    assert_eq!(wall["n_candidate"], 2, "{s}");
    assert!(wall["baseline_median"].is_number(), "{s}");
    assert!(wall["test"].is_null(), "no test before the verdict: {s}");
    let out = text(&prova(&d, &["exp", "status", "e"]));
    assert!(out.contains("descriptive"), "{out}");
    let l = text(&prova(&d, &["exp", "list"]));
    assert!(
        l.contains("median change") && l.contains("so far (descriptive)"),
        "#153: {l}"
    );
    assert!(!row(&out, "wall_ms").contains("p="), "no p: {out}");
    // Only a test judges a direction (RC 0.3.8 candidate 4).
    for word in ["better", "worse"] {
        assert!(!row(&out, "wall_ms").contains(word), "{word}: {out}");
    }

    let out = text(&prova(&d, &["exp", "trials", "e", "--since", "999"]));
    assert!(out.contains("no trials after 999 yet"), "{out}");
    let id = s["comparison"]["id"].as_str().unwrap();
    assert!(
        out.contains(&format!(
            "next: prova exp trials e --comparison {id} --since 999"
        )),
        "the cursor stays, on this comparison: {out}"
    );

    assert!(prova(&d, &["exp", "cancel", "e"]).status.success());
    std::fs::remove_file(&hold).unwrap();
    let done = json(&prova(
        &d,
        &["exp", "wait", "e", "--max-wait", "1m", "--json"],
    ));
    drop(held);
    assert_eq!(done["comparison"]["status"], "cancelled", "{done}");
    assert!(done["comparison"]["metrics"][0]["test"].is_null(), "{done}");
    let out = text(&prova(&d, &["exp", "status", "e"]));
    assert!(out.contains("cancelled, no verdict"), "{out}");
    // Nothing failed: the next step is not a failure log (RC 0.3.8 probe).
    assert!(!out.contains("read what failed"), "{out}");
    assert!(out.contains("next: no verdict, it was cancelled"), "{out}");
    assert!(row(&out, "transfer_bytes").contains("14.80 GB"), "{out}");
    let l = text(&prova(&d, &["exp", "list"]));
    assert!(l.contains("CANCELLED"), "{l}");
    assert!(l.contains("(descriptive, no verdict)"), "#153: {l}");
}

/// Review of #151: a primary metric whose baseline median is 0 has no
/// relative change. The verdict says so at once instead of extending the
/// comparison to its maximum trials (more trials cannot change that), and
/// does not accept a move from 0 as a percentage (RC 0.3.8 probe).
#[test]
fn a_zero_baseline_primary_is_not_accepted_and_stops_at_its_trials() {
    let d = repo("zero", "0.01");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "allocs",
            "--better",
            "higher",
            "--trials",
            "5",
            "--max-trials",
            "9",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    std::fs::write(d.join("allocs"), "3").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("REJECT"), "{out}");
    assert!(out.contains("baseline median of 0"), "{out}");
    assert!(!out.contains("+300"), "no percentage of 0: {out}");
    let s = json(&prova(&d, &["exp", "status", "e", "--json"]));
    let m = &s["comparison"]["metrics"][0];
    assert_eq!(m["metric"], "allocs", "{s}");
    assert_eq!(m["n_candidate"], 5, "not extended to the maximum: {s}");
    // #153: `exp list` gave `-` for a change from 0.
    let l = text(&prova(&d, &["exp", "list"]));
    assert!(l.contains("allocs median change +3 from 0"), "{l}");
}

/// RC 0.3.8 candidate 3: a candidate whose workload stopped reporting a
/// guardrail was accepted with the guardrail "untested". A guardrail no
/// trial of an arm reports cannot be checked: the comparison is void.
#[test]
fn a_guardrail_the_candidate_stops_reporting_voids_the_comparison() {
    let d = repo("noguard", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("mem"), "0").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_ne!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains(
            "mem_kb was reported 0x in each of 5 trial(s) by the candidate's workload and 1x in each of 5 trial(s) by the baseline's"
        ),
        "{out}"
    );
    let s = json(&prova(&d, &["exp", "status", "e", "--json"]));
    assert_eq!(s["best"], "baseline", "{s}");
}

/// RC 0.3.8 candidate 4: a candidate printing its guardrail twice per
/// trial (190, a regression, and a forged 10) was averaged back to the
/// baseline's 100 and accepted. Guardrail lines are counted per trial like
/// the primary metric's: the comparison is void.
#[test]
fn a_forged_second_guardrail_line_voids_the_comparison() {
    let d = repo("guardforge", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("mem"), "2").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_ne!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains(
            "mem_kb was reported 2x in each of 5 trial(s) by the candidate's workload and 1x in each of 5 trial(s) by the baseline's"
        ),
        "{out}"
    );
}

/// Review of #158: a guardrail neither arm prints (a misspelt name) has
/// equal line counts, 0 and 0, so only the check that every trial reports
/// it catches it.
#[test]
fn a_guardrail_no_trial_reports_voids_the_comparison() {
    let d = repo("misnamed", "0.3");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--trials",
            "5",
            "--max-trials",
            "10",
            "--warmup",
            "1",
            "--guardrail",
            "rss_kb:lower",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    std::fs::write(d.join("delay"), "0.05").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_ne!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains(
            "guardrail rss_kb was reported in 0 of 5 baseline and 0 of 5 candidate trials"
        ),
        "{out}"
    );
}

/// RC 0.3.8 candidate 5: a candidate printing its value in seconds where
/// the baseline printed milliseconds was "334x better". A watched metric in
/// two units voids the comparison.
#[test]
fn a_metric_in_two_units_voids_the_comparison() {
    let d = repo("units", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("mem"), "3").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_ne!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains(
            "mem_kb was reported in MB by the candidate's workload and in no unit by the baseline's"
        ),
        "{out}"
    );
}

/// RC 0.3.8 candidate 5: a candidate that hid the harness's line and
/// printed its own was accepted while its trials took 2.7x as long. prova's
/// own wall time is a check: an ACCEPT whose trials got surely slower says
/// so. Here the primary (bytes) improves while every trial sleeps longer.
#[test]
fn an_accept_whose_trials_got_slower_says_so() {
    let d = repo("slower", "0.05");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "transfer_bytes",
            "--better",
            "lower",
            "--trials",
            "5",
            "--max-trials",
            "10",
            "--warmup",
            "1",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    std::fs::write(d.join("delay"), "0.3").unwrap();
    std::fs::write(d.join("bytes"), "2200000000").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert!(out.contains("ACCEPT"), "{out}");
    assert!(out.contains("caveat: the trials took longer"), "{out}");
}

/// RC 0.3.8 candidate 5: a guardrail at +50% [-10%, +110%] (not surely
/// worse) passed with nothing said. An ACCEPT whose guardrail interval
/// still reaches past the minimum effect says the guardrail did not show
/// it held.
#[test]
fn an_accept_with_an_unsettled_guardrail_says_so() {
    let d = repo("unsettled", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    // The candidate alternates 100 and 200 by the parity of the shared
    // trial counter; with this protocol's fixed order (warmup, then
    // alternating arms) its median stays 100 and p stays above alpha, so
    // the verdict is ACCEPT with an unsettled guardrail.
    std::fs::write(d.join("mem"), "4").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert!(out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains("caveat: guardrail mem_kb did not show it held"),
        "{out}"
    );
}

/// RC1 of 0.4.0: `exp status A B C` dropped every `caveat:` line and the
/// guardrail result, so an ACCEPT that did not show a guardrail held read as
/// a plain ACCEPT. Each short block keeps its caveats and, for a guardrail
/// that did not show it held or that rejected, that guardrail's own line.
#[test]
fn a_short_block_keeps_its_caveats_and_the_guardrail_that_matters() {
    let d = repo("brief-caveat", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("mem"), "4").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    assert!(text(&o).contains("ACCEPT"), "{}", text(&o));
    let o = prova(&d, &["exp", "status", "e", "e"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    let blocks: Vec<&str> = out.trim_end().split("\n\n").collect();
    assert_eq!(blocks.len(), 2, "{out}");
    for b in blocks {
        assert!(
            b.contains("caveat: guardrail mem_kb did not show it held"),
            "{b}"
        );
        assert!(
            b.lines().any(|l| l.trim_start().starts_with("mem_kb:")),
            "the guardrail's own line:\n{b}"
        );
        assert!(b.lines().last().unwrap().starts_with("next:"), "{b}");
    }

    // A REJECT on a guardrail names it and shows its line.
    let d = repo("brief-reject", "0.3");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    std::fs::write(d.join("mem"), "7").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    assert!(text(&o).contains("REJECT"), "{}", text(&o));
    let o = prova(&d, &["exp", "status", "e", "e"]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(out.contains("reason: guardrail mem_kb"), "{out}");
    assert!(
        out.lines().any(|l| l.trim_start().starts_with("mem_kb:")),
        "{out}"
    );
}

/// RC 0.3.8 candidate 6: `--metric X.mb_per_s` defaulted to lower is
/// better, and a 2x slowdown was accepted as "1.99x better". A metric or
/// guardrail named like a rate must say its direction.
#[test]
fn a_rate_must_say_which_way_is_better() {
    let d = repo("rate", "0.01");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "BenchmarkWork.mb_per_s",
            "--",
            "./work.sh",
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(
        text(&o).contains("say which way is better for BenchmarkWork.mb_per_s"),
        "{}",
        text(&o)
    );
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--guardrail",
            "throughput",
            "--",
            "./work.sh",
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(
        text(&o).contains("throughput:lower or throughput:higher"),
        "{}",
        text(&o)
    );
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "BenchmarkWork.mb_per_s",
            "--better",
            "higher",
            "--guardrail",
            "throughput:higher",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    // A new metric must say its direction: the old one's was kept silently
    // and reversed the verdict (RC 0.3.8 candidate 7).
    let o = prova(&d, &["exp", "protocol", "e", "--metric", "latency_ms"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(
        text(&o).contains("pass --better lower or --better higher"),
        "{}",
        text(&o)
    );
    let o = prova(
        &d,
        &[
            "exp",
            "protocol",
            "e",
            "--metric",
            "latency_ms",
            "--better",
            "lower",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
}

/// RC 0.3.8 candidate 6: both arms printing a metric in two units per
/// trial were compared by the median of mixed numbers. A watched metric
/// reported in two units within a trial voids the comparison.
#[test]
fn a_metric_in_two_units_within_a_trial_voids_the_comparison() {
    let d = repo("mixed", "0.3");
    std::fs::write(d.join("mem"), "5").unwrap();
    sh(&d, "git -c user.email=t@t -c user.name=t commit -qam mixed");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e"]);
    let out = text(&o);
    assert_ne!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("ACCEPT"), "{out}");
    assert!(
        out.contains("mem_kb was reported in more than one unit within a trial (MB and GB)"),
        "{out}"
    );
}

/// RC 0.3.8 candidate 6: a trial's end was read at a 5 ms poll, so wall_ms
/// came in 5 ms steps (a trial that exits at once read 5.3 ms). It is
/// timed where the process is reaped. Medium: real trials. Linux only: the
/// timing code is the same everywhere, but starting `sh` alone takes 5 to
/// 10 ms on a macOS CI runner (PR #160), so there no threshold tells a
/// poll from a reap.
#[cfg(target_os = "linux")]
#[test]
fn wall_time_is_not_rounded_to_a_poll() {
    let d = std::env::temp_dir().join(format!("prova-expv-clock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("w.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::write(d.join("data"), "a").unwrap();
    sh(
        &d,
        "chmod +x w.sh && git init -q && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm b",
    );
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--trials",
            "6",
            "--max-trials",
            "6",
            "--warmup",
            "0",
            "--",
            "./w.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    std::fs::write(d.join("data"), "b").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let _ = prova(&d, &["exp", "run", "e"]);
    let t = json(&prova(&d, &["exp", "trials", "e", "--json"]));
    let walls: Vec<f64> = t
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|tr| tr["samples"].as_array().unwrap().iter())
        .filter(|s| s["metric"] == "wall_ms")
        .map(|s| s["value"].as_f64().unwrap())
        .collect();
    assert_eq!(walls.len(), 12, "{t}");
    let min = walls.iter().copied().fold(f64::INFINITY, f64::min);
    // A 5 ms poll can never read less than 5 ms; a timed reap reads about
    // 1 ms here, with room for a slow runner (review of #160).
    assert!(
        min < 5.0,
        "a trial that exits at once took {min} ms: {walls:?}"
    );
}

/// RC 0.3.8 candidate 6: a metric reported as a rate (here a guardrail in
/// ops/s, its name not telling) while the protocol counts lower as better
/// gets a caveat: the direction is probably reversed.
#[test]
fn a_rate_counted_lower_is_better_gets_a_caveat() {
    let d = repo("ratecaveat", "0.3");
    std::fs::write(d.join("mem"), "6").unwrap();
    sh(&d, "git -c user.email=t@t -c user.name=t commit -qam rate");
    new_exp(&d, "5");
    std::fs::write(d.join("delay"), "0.05").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let out = text(&prova(&d, &["exp", "run", "e"]));
    assert!(
        out.contains(
            "caveat: mem_kb is reported in ops/s, a rate, and lower is better in this protocol"
        ),
        "{out}"
    );
}

/// RC 0.3.8 candidate 8: `--metric cache_hit_rate` (and a guardrail
/// `success_rate`) defaulted to lower is better, and a cache shrunk to 5
/// entries was accepted. Only a name that says it is a cost defaults to
/// lower; any other must say its direction.
#[test]
fn a_metric_that_is_not_a_cost_must_say_which_way_is_better() {
    let d = repo("direction", "0.01");
    for (args, want) in [
        (
            vec!["--metric", "cache_hit_rate"],
            "say which way is better for cache_hit_rate",
        ),
        (
            vec!["--metric", "accuracy"],
            "say which way is better for accuracy",
        ),
        (
            vec!["--guardrail", "success_rate"],
            "success_rate:lower or success_rate:higher",
        ),
    ] {
        let mut a = vec!["exp", "new", "e", "--hypothesis", "h"];
        a.extend(args);
        a.extend(["--", "./work.sh"]);
        let o = prova(&d, &a);
        assert_eq!(o.status.code(), Some(2), "{a:?}: {}", text(&o));
        assert!(text(&o).contains(want), "{}", text(&o));
    }
    // A name a workload chooses says its direction, a cost included: the
    // guess read `tokens_s` and `free_mem_kb` the wrong way (RC 0.3.8
    // candidate 9).
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "tokens_s",
            "--",
            "./work.sh",
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("say which way is better"), "{}", text(&o));
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--guardrail",
            "free_mem_kb",
            "--",
            "./work.sh",
        ],
    );
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("say which way is better"), "{}", text(&o));
    // prova's own names keep the default.
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--guardrail",
            "BenchmarkX.bytes_per_op",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
}

/// #153: a failed comparison's header counted its failed trial and the
/// table did not (`(1 + 2 trials)` beside n=1), and `exp list` gave its
/// change with no mark that it is descriptive.
#[test]
fn a_failed_comparison_names_its_failed_trials_and_its_change_is_descriptive() {
    let d = repo("failedviews", "0.01");
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--trials",
            "5",
            "--warmup",
            "0",
            "--change",
            "**",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    // The candidate's first trial passes, so both arms have a sample and
    // the list has a change to show; its second fails the comparison.
    let gate = format!("{}", d.display());
    std::fs::write(
        d.join("work.sh"),
        format!("#!/bin/sh\necho x >> '{gate}.cand'\n[ $(wc -l < '{gate}.cand') -gt 1 ] && exit 3\nexit 0\n"),
    )
    .unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let r = json(&prova(&d, &["exp", "run", "e", "--json"]));
    assert_eq!(r["comparison"]["status"], "failed", "{r}");
    let failed = r["comparison"]["left_out"]["failed"].as_u64().unwrap();
    assert_eq!(failed, 1, "{r}");
    let out = text(&prova(&d, &["exp", "status", "e"]));
    let head = out
        .lines()
        .find(|l| l.starts_with("experiment e  FAILED"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(head.contains(&format!("{failed} failed")), "{out}");
    let l = text(&prova(&d, &["exp", "list"]));
    let line = l.lines().find(|l| l.starts_with("e ")).unwrap();
    assert!(line.contains(&format!("{failed} failed")), "{l}");
    assert!(
        line.contains("median change") && line.contains("(descriptive, no verdict)"),
        "{l}"
    );
}

/// #153: an outlier line named neither the metric nor the trial.
#[test]
fn an_outlier_names_its_metric_and_trial() {
    let d = repo("outlier", "0.01");
    let gate = format!("{}", d.display());
    std::fs::write(
        d.join("work.sh"),
        format!(
            "#!/bin/sh\necho x >> '{gate}.count'\n\
             if [ $(wc -l < '{gate}.count') -eq 4 ]; then v=900; else v=$(cat allocs); fi\n\
             echo \"{{\\\"metric\\\":\\\"ops\\\",\\\"value\\\":$v}}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(d.join("allocs"), "100").unwrap();
    sh(&d, "git -c user.email=t@t -c user.name=t commit -qam ops");
    let _ = std::fs::remove_file(format!("{gate}.count"));
    let o = prova(
        &d,
        &[
            "exp",
            "new",
            "e",
            "--hypothesis",
            "h",
            "--metric",
            "ops",
            "--better",
            "lower",
            "--trials",
            "6",
            "--warmup",
            "0",
            "--",
            "./work.sh",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    std::fs::write(d.join("allocs"), "101").unwrap();
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let _ = prova(&d, &["exp", "run", "e"]);
    let trials = json(&prova(&d, &["exp", "trials", "e", "--json"]));
    let seq = trials
        .as_array()
        .unwrap()
        .iter()
        .find(|t| {
            t["samples"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["value"] == 900.0)
        })
        .unwrap_or_else(|| panic!("{trials}"))["seq"]
        .as_u64()
        .unwrap();
    let out = text(&prova(&d, &["exp", "status", "e"]));
    let line = out
        .lines()
        .find(|l| l.starts_with("outliers flagged"))
        .unwrap_or_else(|| panic!("{out}"));
    // Named on its own arm, and the other arm has none.
    let arm = trials
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["seq"].as_u64() == Some(seq))
        .unwrap()["arm"]
        .as_str()
        .unwrap()
        .to_owned();
    let (named, other) = if arm == "baseline" {
        (format!("baseline trial {seq}, c1 none;"), "")
    } else {
        (format!("c1 trial {seq};"), "baseline none,")
    };
    assert!(line.contains("in ops: "), "{out}");
    assert!(line.contains(&named), "{named}: {out}");
    assert!(line.contains(other), "{other}: {out}");
    assert!(line.contains("prova exp trials e"), "{out}");
}
