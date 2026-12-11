//! Trace conformance (ADR 0011): replay traces generated from `spec/run.qnt`
//! against `Lifecycle` and compare state after every step.
//!
//! Committed traces live in `tests/traces/`. CI also generates fresh ones and
//! points `PROVA_TRACE_DIR` at them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use prova_core::lifecycle::Lifecycle;
use prova_core::model::{Outcome, Status};
use serde_json::Value;

fn tag(v: &Value) -> &str {
    v["tag"].as_str().expect("sum type tag")
}

fn pick<'a>(state: &'a Value, name: &str) -> &'a Value {
    &state["mbt::nondetPicks"][name]["value"]
}

fn status(v: &Value) -> Status {
    Status::parse(&tag(v).to_lowercase()).expect("status")
}

fn outcome(v: &Value) -> Outcome {
    Outcome::parse(&tag(v).to_lowercase()).expect("outcome")
}

fn int(v: &Value) -> u64 {
    v["#bigint"].as_str().expect("bigint").parse().expect("int")
}

/// Signed: the spec's `NOEXIT` is -1.
fn sint(v: &Value) -> i64 {
    v["#bigint"].as_str().expect("bigint").parse().expect("int")
}

/// The spec's exit code as the lifecycle's: -1 is no exit code.
fn spec_exit(state: &Value) -> Option<i32> {
    match sint(&state["exitCode"]) {
        -1 => None,
        c => Some(c as i32),
    }
}

fn spec_open(state: &Value) -> BTreeSet<String> {
    state["open"]["#set"]
        .as_array()
        .expect("set")
        .iter()
        .map(|t| t.as_str().expect("str").to_owned())
        .collect()
}

fn spec_outcomes(state: &Value) -> BTreeMap<String, Outcome> {
    state["outcomes"]["#map"]
        .as_array()
        .expect("map")
        .iter()
        .map(|kv| (kv[0].as_str().expect("key").to_owned(), outcome(&kv[1])))
        .collect()
}

fn replay(path: &PathBuf) -> usize {
    let text = std::fs::read_to_string(path).expect("read trace");
    let trace: Value = serde_json::from_str(&text).expect("parse trace");
    let states = trace["states"].as_array().expect("states");
    let mut l = Lifecycle::new();
    // STALL, KILL and CEILING of the spec, in ticks.
    l.set_limits(2, 3, 3);
    for (i, s) in states.iter().enumerate() {
        let action = s["mbt::actionTaken"].as_str().unwrap_or("init");
        let t = || pick(s, "t").as_str().expect("t").to_owned();
        let r = match action {
            "init" | "setInputs" => Ok(()),
            "start" => l.start(),
            "testStarted" => l.test_started(&t()),
            "testFinished" => l.test_finished(&t(), outcome(pick(s, "o"))),
            "testRepeated" => l.test_repeated(&t(), outcome(pick(s, "o"))),
            "superseded" => l.supersede(&t(), pick(s, "b").as_str().expect("b")),
            "exited" => l.exited(match sint(pick(s, "code")) {
                -1 => None,
                c => Some(c as i32),
            }),
            "tick" => l.tick(1),
            "lockBlocked" => l.lock_blocked(pick(s, "foreign").as_bool().expect("foreign")),
            "lockReleased" => l.lock_released(),
            "lockWaitExceeded" => l.lock_wait_exceeded().map(|_| ()),
            // No `exited` step before it: the run has no exit code, as in the
            // spec (a failure when Finished).
            "end" => l.end(status(pick(s, "s"))).map(|_| ()),
            "cancelCreated" => l.end(Status::Cancelled).map(|_| ()),
            "late" => match l.test_finished(&t(), outcome(pick(s, "o"))) {
                Err(_) => Ok(()),
                Ok(()) => panic!("{path:?} step {i}: engine accepted a late event"),
            },
            other => panic!("unknown action {other}"),
        };
        r.unwrap_or_else(|e| panic!("{path:?} step {i} {action}: engine refused: {e}"));
        let ctx = format!("{path:?} step {i} after {action}");
        assert_eq!(l.status(), status(&s["status"]), "{ctx}: status");
        assert_eq!(l.open(), &spec_open(s), "{ctx}: open tests");
        assert_eq!(l.outcomes(), &spec_outcomes(s), "{ctx}: outcomes");
        assert_eq!(l.dropped(), int(&s["dropped"]), "{ctx}: dropped");
        assert_eq!(l.exit_code(), spec_exit(s), "{ctx}: exit code");
        let c = l.clocks();
        assert_eq!(
            c.waiting(),
            s["waiting"].as_bool().unwrap(),
            "{ctx}: waiting"
        );
        assert_eq!(c.idle(), int(&s["idle"]), "{ctx}: idle clock");
        assert_eq!(c.active(), int(&s["active"]), "{ctx}: kill clock");
        assert_eq!(c.waited(), int(&s["waited"]), "{ctx}: lock wait");
        assert_eq!(
            c.lock_killed(),
            s["lockKilled"].as_bool().unwrap(),
            "{ctx}: lockKilled"
        );
        // noStallWhileWaiting: a waiting run's stall clock (STALL = 2) is
        // below its limit.
        assert!(
            !c.waiting() || c.idle() < 2,
            "{ctx}: waiting with idle clock"
        );
        assert!(!c.waiting() || c.active() < 3, "{ctx}: waiting past kill");
        let spec_verdict = match tag(&s["verdict"]) {
            "Undecided" => None,
            "Pass" => Some(Outcome::Passed),
            "Fail" => Some(Outcome::Failed),
            "Error" => Some(Outcome::Errored),
            v => panic!("{ctx}: unknown verdict {v}"),
        };
        let verdict = if l.status() == Status::Cancelled && action == "cancelCreated" {
            Some(Outcome::Errored)
        } else {
            l.verdict()
        };
        assert_eq!(verdict, spec_verdict, "{ctx}: verdict");
    }
    states.len()
}

fn trace_files(dir: PathBuf) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{dir:?}: {e}"))
        .map(|e| e.expect("entry").path())
        .filter(|p| p.to_string_lossy().ends_with(".itf.json"))
        .collect();
    v.sort();
    v
}

#[test]
fn engine_conforms_to_run_spec() {
    let dir = std::env::var_os("PROVA_TRACE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/traces"));
    let files = trace_files(dir);
    assert!(!files.is_empty(), "no traces found");
    let steps: usize = files.iter().map(replay).sum();
    assert!(steps > files.len(), "traces have no steps");
}

/// The committed traces must reach every (Finished, exit) pair of the spec's
/// `EXITS`, or a wrong `decide` in the engine could pass replay unseen.
/// Fresh CI traces are random and are not held to this.
#[test]
fn committed_traces_cover_every_finished_exit_pair() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/traces");
    let mut seen = BTreeSet::new();
    for f in trace_files(dir) {
        let t: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let last = t["states"].as_array().unwrap().last().unwrap();
        if tag(&last["status"]) == "Finished" {
            seen.insert(sint(&last["exitCode"]));
        }
    }
    let want: BTreeSet<i64> = [0, 1, 126, 127, 141, -1].into_iter().collect();
    let missing: Vec<_> = want.difference(&seen).collect();
    assert!(
        missing.is_empty(),
        "no committed trace ends Finished with exit {missing:?}; regenerate (scripts/spec-traces.sh) and keep a covering set"
    );
}
