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
/// (`mem_kb`) and a secondary metric in bytes read from the file `bytes`.
fn repo(name: &str, delay: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-expv-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("delay"), delay).unwrap();
    std::fs::write(d.join("bytes"), "14800000000").unwrap();
    std::fs::write(
        d.join("work.sh"),
        "#!/bin/sh\nsleep $(cat delay)\necho '{\"metric\":\"mem_kb\",\"value\":100}'\necho \"{\\\"metric\\\":\\\"transfer_bytes\\\",\\\"value\\\":$(cat bytes),\\\"unit\\\":\\\"bytes\\\"}\"\n",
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
            "mem_kb",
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
    assert_eq!(names, ["wall_ms", "mem_kb", "transfer_bytes"], "{s}");
    let m = &metrics[2];
    assert_eq!(m["role"], "secondary", "{s}");
    assert_eq!(m["unit"], "bytes", "{s}");
    assert_eq!(m["n_baseline"], 6, "{s}");
    assert_eq!(m["baseline_median"], 14_800_000_000.0, "{s}");
    assert_eq!(m["candidate_median"], 2_200_000_000.0, "{s}");
    assert_eq!(m["test"]["in_verdict"], false, "{s}");
    assert!(m["test"]["p"].is_number(), "{s}");
    let p = &metrics[0];
    assert_eq!(p["role"], "primary", "{s}");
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
    let header = out.lines().next().unwrap();
    for col in ["seq", "arm", "state", "wall_ms", "mem_kb"] {
        assert!(header.contains(col), "{col}: {out}");
    }
    assert!(out.contains("warmup"), "warmups are listed, marked: {out}");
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
        out.lines().next().unwrap().contains("transfer_bytes"),
        "{out}"
    );
    assert!(out.contains("2.20 GB"), "{out}");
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
    for want in ["best=c1", "ACCEPT", "c1 vs baseline", "wall_ms"] {
        assert!(line.contains(want), "{want:?}: {out}");
    }
    let l = json(&prova(&d, &["exp", "list", "--json"]));
    assert_eq!(l[0]["experiment"], "e", "{l}");
    assert_eq!(l[0]["best"], "c1", "{l}");
    assert_eq!(l[0]["latest"]["verdict"], "accept", "{l}");
    assert!(l[0]["latest"]["change"].as_f64().unwrap() < -0.5, "{l}");
}

/// #147 §5, §6, ADR 0039 §2: a running or cancelled comparison shows what
/// it has measured, descriptive only (no p before the verdict); `exp wait`
/// is short while the comparison runs.
#[test]
fn a_comparison_without_a_verdict_shows_medians_and_no_test() {
    let d = repo("running", "0.3");
    new_exp(&d, "10");
    assert!(prova(&d, &["exp", "candidate", "e"]).status.success());
    let o = prova(&d, &["exp", "run", "e", "--max-wait", "3s"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(5), "{out}");
    assert!(
        !out.contains("hypothesis:"),
        "a timed-out wait is short: {out}"
    );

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
    assert!(wall["n_baseline"].as_u64().unwrap() >= 1, "{s}");
    assert!(wall["baseline_median"].is_number(), "{s}");
    assert!(wall["test"].is_null(), "no test before the verdict: {s}");
    let out = text(&prova(&d, &["exp", "status", "e"]));
    assert!(out.contains("descriptive"), "{out}");
    assert!(!row(&out, "wall_ms").contains("p="), "no p: {out}");

    assert!(prova(&d, &["exp", "cancel", "e"]).status.success());
    let done = json(&prova(
        &d,
        &["exp", "wait", "e", "--max-wait", "1m", "--json"],
    ));
    assert_eq!(done["comparison"]["status"], "cancelled", "{done}");
    assert!(done["comparison"]["metrics"][0]["test"].is_null(), "{done}");
    let out = text(&prova(&d, &["exp", "status", "e"]));
    assert!(out.contains("cancelled, no verdict"), "{out}");
    assert!(row(&out, "transfer_bytes").contains("14.80 GB"), "{out}");
    let l = text(&prova(&d, &["exp", "list"]));
    assert!(l.contains("CANCELLED"), "{l}");
}
