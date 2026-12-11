//! Medium (a real SQLite file): runs recorded before scopes existed have no
//! `scope` or `head` in their origin. They are placed by their directory,
//! and `last` and the run list still find them (ADR 0040 section 4).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use prova_core::store::{NewRun, Store};
use serde_json::json;

#[test]
fn runs_without_a_recorded_scope_are_placed_by_their_directory() {
    let d = std::env::temp_dir().join(format!("prova-legacy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let s = Store::open_dir(&d, &d.join("store")).unwrap();
    let v = json!({});
    let spec = json!({"command": {"argv": ["true"]}, "stall_after_ms": 1, "kill_after_ms": 1});
    let add = |id: &str, cwd: &str, origin: &serde_json::Value, ms: u64| {
        s.create_run(&NewRun {
            id,
            suite: "t",
            spec: &spec,
            cwd,
            code: "nogit",
            env: &v,
            machine: &v,
            origin,
            created_ms: ms,
        })
        .unwrap();
    };
    add("a1", "/work/one", &v, 1);
    add("a2", "/work/two", &v, 2);
    add("a3", "/work/one", &json!({"scope": "/work/one"}), 3);
    let one: Vec<String> = s
        .recent_runs_in("/work/one", 10)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(one, ["a3", "a1"]);
    assert_eq!(s.resolve_run_in("last", Some("/work/two")).unwrap(), "a2");
    assert_eq!(s.resolve_run_in("last", Some("/work/one")).unwrap(), "a3");
    assert_eq!(s.resolve_run("last").unwrap(), "a3");
    assert!(s.resolve_run_in("last", Some("/work/none")).is_err());
}
