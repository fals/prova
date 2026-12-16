//! Compact output for agents: failures first, counts for the rest, and the
//! next useful command.

use prova_core::engine::{Summary, WaitReason};
use prova_core::ids::format_duration;
use prova_core::model::{Level, Outcome, Status};
use prova_core::store::RunRow;

fn level_name(l: Level) -> &'static str {
    match l {
        Level::Opaque => "opaque (run outcome only)",
        Level::ResultFiles => "result files",
        Level::Recognized => "recognized output",
        Level::Native => "native stream",
    }
}

/// Where a slow budget came from; "3x its usual time" is not what applied
/// when its usual time is so short that the 1 s minimum did (round 15:
/// "3x its usual time" for a test whose p50 is 0 ms).
fn budget_why(t: &prova_core::engine::SlowTest) -> &'static str {
    match t.budget_from {
        prova_core::model::BudgetFrom::History if t.budget_ms <= 1000 => {
            "the 1 s minimum; it usually takes far less"
        }
        b => b.describe(),
    }
}

/// The verdict or state in words: how a headline and a batch line begin.
pub fn verdict(s: &Summary) -> String {
    headline(s)
}

fn headline(s: &Summary) -> String {
    match s.reason {
        WaitReason::Running if s.waiting.is_some() => "WAITING (on a lock; not stalled)".into(),
        WaitReason::Running => "RUNNING".into(),
        WaitReason::Stall => "STALLED (still running, no verdict)".into(),
        WaitReason::Slow => "SLOW TEST (run still going)".into(),
        WaitReason::Failure => "FAILING (run still going)".into(),
        WaitReason::Done => match (s.status, s.outcome) {
            // The exit code is the verdict (ADR 0041): a pass is PASSED, and
            // what else was seen is a note or a warning below the headline.
            // "PASSED ... exit 100" read as a contradiction (round 14).
            (Status::Finished, Some(Outcome::Passed)) if s.exit_code.is_some_and(|c| c != 0) => {
                // Only runs recorded before ADR 0034 (a quarantine never
                // passes a run now).
                "PASSED (quarantined failures set aside)".into()
            }
            // Exit 0 with failures reported beside it: the verdict stays
            // (the exit code), the headline says why the counts disagree
            // with it, and the note below says the likely cause (#176).
            (Status::Finished, Some(Outcome::Passed)) => {
                let reported = (s.counts.failed + s.counts.errored)
                    .max(s.framework.map_or(0, |(_, failed)| failed));
                match reported {
                    0 => "PASSED".into(),
                    1 => "PASSED (exit 0; 1 failure reported: see note)".into(),
                    n => format!("PASSED (exit 0; {n} failures reported: see note)"),
                }
            }
            (Status::Finished, Some(Outcome::Errored)) => "ERRORED".into(),
            (Status::Finished, _) => "FAILED".into(),
            (st, _) => st.as_str().to_uppercase(),
        },
    }
}

/// What a candidate may not change without `--change` (`HARNESS_FILES`).
const PROTECTED: &str = "tests, benchmarks or build files (test and bench files and directories, Makefile and *.sh, Cargo.toml, go.mod, package.json, pyproject.toml, pom.xml, build.gradle*, *.csproj, runner configs)";

/// Strips terminal control sequences from text that came from the process
/// under test before it reaches a terminal.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // ESC [ params final-byte (CSI), or ESC + one char (e.g. "(B").
            match chars.next() {
                Some('[') => {
                    for d in chars.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                Some('(' | ')') => {
                    chars.next();
                }
                _ => {}
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
        }
    }
    out
}

pub fn summary(s: &Summary, json: bool) {
    summary_until(s, json, None);
}

/// A summary whose `next:` continues the same wait (`--until done`).
pub fn summary_until(s: &Summary, json: bool, until: Option<prova_core::engine::Until>) {
    print_summary(s, json, until);
}

fn print_summary(s: &Summary, json: bool, until: Option<prova_core::engine::Until>) {
    if json {
        println!("{}", serde_json::to_string(s).unwrap_or_default());
        return;
    }
    print_block(s, until, true);
}

/// The final block of one run: output excerpt (not a pass only), headline,
/// details, and `next:` unless a batch prints its own (ADR 0040 sections 1
/// and 3).
pub fn print_block(s: &Summary, until: Option<prova_core::engine::Until>, with_next: bool) {
    let dur = format_duration(std::time::Duration::from_millis(s.elapsed_ms));
    // ADR 0040 section 1: one final block, read whole. What the run itself
    // printed comes first, and only for a run that did not pass (the
    // excerpt is empty for a pass); then the block: the headline (verdict,
    // run, suite, counts), failures, warnings and notes, `next:` last.
    if !s.output_tail.is_empty() {
        println!("output (last {} lines):", s.output_tail.len());
        for l in &s.output_tail {
            println!("  | {}", clean(l));
        }
    }
    let c = &s.counts;
    let seen = c.results();
    // When the framework counted more than prova saw, say both (ADR 0018).
    let counted = match s.framework {
        Some((n, f)) if n > seen => {
            format!(" seen individually; the framework counted {n} ({f} failed)")
        }
        _ => String::new(),
    };
    // Errored includes tests cut off by the end of the run: say how many.
    let unfinished = s
        .failures
        .iter()
        .filter(|f| {
            f.message
                .as_deref()
                .is_some_and(|m| m.starts_with("test did not finish"))
        })
        .count();
    let errored = if unfinished > 0 {
        format!(
            "{} errored, {unfinished} unfinished",
            c.errored.saturating_sub(unfinished as u64)
        )
    } else {
        format!("{} errored", c.errored)
    };
    let mut line = format!("{}  run {}  suite {}  {dur}", headline(s), s.run, s.suite);
    if let Some(code) = s.exit_code {
        line.push_str(&format!("  exit {code}"));
    }
    if seen > 0 || !counted.is_empty() {
        line.push_str(&format!(
            "  tests: {} passed, {} failed, {errored}, {} skipped{}{}{counted}",
            c.passed,
            c.failed,
            c.skipped,
            // A selection's runner reports the tests it filtered out as
            // skipped (round 16: read as disabled tests).
            if s.selection.is_some() && c.skipped > 0 {
                " (or not selected)"
            } else {
                ""
            },
            if c.subtests > 0 {
                format!(
                    " (and {} subtest{}, {} failed{})",
                    c.subtests,
                    if c.subtests == 1 { "" } else { "s" },
                    c.subtests_failed,
                    if c.subtests_skipped > 0 {
                        format!(", {} skipped", c.subtests_skipped)
                    } else {
                        String::new()
                    }
                )
            } else {
                String::new()
            }
        ));
    }
    println!("{line}");
    // While running, the level is what prova has seen so far: result files
    // and late streams can raise it at the end (round 7).
    let so_far = if s.status.is_terminal() {
        ""
    } else {
        " so far"
    };
    println!(
        "command: `{}`  level{so_far} {}{}  code {}",
        s.command,
        level_name(s.level),
        if s.with_result_files {
            " + result files"
        } else {
            ""
        },
        s.code
    );
    for f in &s.failures {
        // An errored test is not a failed assertion; a test cut off by the
        // end of the run is neither (round 5).
        let tag = failure_tag(f.outcome, f.message.as_deref());
        match &f.message {
            Some(m) => println!(
                "  {tag} {}{}: {}",
                failure_name(f),
                context(f),
                clean(&first_lines(m, 3))
            ),
            None => println!("  {tag} {}{}", failure_name(f), context(f)),
        }
    }
    if let Some(w) = &s.waiting {
        println!("{}", waiting_line(w));
    }
    if let Some(ms) = s.stalled_ms {
        println!(
            "stalled: no activity for {}",
            format_duration(std::time::Duration::from_millis(ms))
        );
    }
    if !s.skipped_tests.is_empty() {
        let names: Vec<String> = s.skipped_tests.iter().map(|t| clean(t)).collect();
        let more = (s.counts.skipped as usize).saturating_sub(names.len());
        println!(
            "skipped: {}{}",
            names.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        );
    }
    if !s.running.is_empty() && s.reason != WaitReason::Failure {
        let names: Vec<String> = s
            .running
            .iter()
            .enumerate()
            .map(|(i, t)| match s.running_for_ms.get(i) {
                Some(ms) if *ms >= 1000 => format!(
                    "{} (for {})",
                    clean(t),
                    format_duration(std::time::Duration::from_millis(*ms))
                ),
                _ => clean(t),
            })
            .collect();
        println!("running now: {}", names.join(", "));
    }
    for t in &s.slow {
        println!(
            "  SLOW {}: running {} (budget {}: {})",
            named(&t.test, t.place.as_deref()),
            format_duration(std::time::Duration::from_millis(t.elapsed_ms)),
            format_duration(std::time::Duration::from_millis(t.budget_ms)),
            budget_why(t)
        );
    }
    for w in &s.warnings {
        println!("warning: {}", clean(w));
    }
    if !s.flaky_passed.is_empty() {
        println!(
            "warning: {} known flaky test(s) passed this time, which proves little: {}",
            s.flaky_passed.len(),
            s.flaky_passed
                .iter()
                .take(5)
                .map(|t| clean(t))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for q in s.quarantined.iter().take(5) {
        println!(
            "quarantined: {} {} ({}; {})",
            named(&q.test, q.place.as_deref()),
            q.result,
            clean(&q.reason),
            expires_in(q.expires_ms)
        );
    }
    if s.quarantined.len() > 5 {
        println!(
            "quarantined: ... and {} more (prova quarantine list)",
            s.quarantined.len() - 5
        );
    }
    for n in &s.notes {
        // The detail line says it already (round 13: printed twice).
        if s.detail.as_deref() == Some(n.as_str()) {
            continue;
        }
        println!("note: {}", clean(n));
    }
    if !s.slowest.is_empty() {
        println!(
            "slow tests: {} (prova slowest)",
            s.slowest
                .iter()
                .map(|t| format!(
                    "{} {}",
                    clean(&t.test),
                    format_duration(std::time::Duration::from_millis(t.duration_ms))
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(d) = &s.detail {
        println!("detail: {d}");
    }
    if !s.leaked.is_empty() {
        // Say what it means (round 13: a bare list of pids, unexplained).
        println!(
            "leaked processes (killed): {:?}: still alive when the command ended (a server or build daemon it started, such as the MSBuild server); prova stopped them",
            s.leaked
        );
    }
    if let Some(h) = &s.history {
        println!("history: {}", history_line(h));
    }
    if with_next {
        println!("next: {}", next(s, until));
    }
}

/// The `next:` text of one run (a batch ends with its first unfinished
/// suite's).
pub fn next_of(s: &Summary, until: Option<prova_core::engine::Until>) -> String {
    next(s, until)
}

/// "expires in 13d", or "expired", from the current time.
pub fn expires_in(expires_ms: u64) -> String {
    let now = prova_core::ids::now_ms();
    if expires_ms <= now {
        "expired".to_owned()
    } else {
        format!("expires in {}d", (expires_ms - now).div_ceil(86_400_000))
    }
}

pub fn slowest(rows: &[prova_core::analysis::SlowRow], json: bool) {
    if json {
        println!("{}", serde_json::to_string(rows).unwrap_or_default());
        return;
    }
    if rows.is_empty() {
        println!("no test durations recorded yet");
        return;
    }
    let labels = suite_labels(rows.iter().map(|r| (clean(&r.test), r.suite.as_str())));
    for (r, label) in rows.iter().zip(labels) {
        println!(
            "p50 {:>7}  p95 {:>7}  {:3} runs  {label}",
            format_duration(std::time::Duration::from_millis(r.p50_ms)),
            format_duration(std::time::Duration::from_millis(r.p95_ms)),
            r.runs,
        );
    }
}

/// Test names, each with `(suite X)` when the name is listed for several
/// suites: one test per suite, whichever suite knows the name (ADR 0037).
pub fn suite_labels<'a>(tests: impl Iterator<Item = (String, &'a str)>) -> Vec<String> {
    let tests: Vec<(String, &str)> = tests.collect();
    tests
        .iter()
        .map(|(name, suite)| {
            if tests.iter().filter(|(n, _)| n == name).count() > 1 {
                format!("{name}  (suite {suite})")
            } else {
                name.clone()
            }
        })
        .collect()
}

/// A test's name with its place when names collide: `tests::flaky (geo)`.
/// A failure's name as listed: its place when shared, and `(quarantined)`
/// when it is a known failure (ADR 0034).
fn failure_name(f: &prova_core::engine::Failure) -> String {
    let name = named(&f.test, f.place.as_deref());
    if f.quarantined {
        format!("{name} (quarantined)")
    } else {
        name
    }
}

pub fn named(test: &str, place: Option<&str>) -> String {
    match place {
        Some(p) => format!(
            "{} {}",
            clean(test),
            prova_core::model::place_label(&clean(p))
        ),
        None => clean(test),
    }
}

fn context(f: &prova_core::engine::Failure) -> String {
    let Some(c) = &f.context else {
        return String::new();
    };
    let mut parts = Vec::new();
    // A test known to be flaky is not a "new failure", whatever its message;
    // a test with no earlier result anywhere is neither new nor old yet.
    // A cancelled or aborted run proves nothing about the code (round 6).
    if c.run_cut_short {
        return " [run cancelled or aborted: no evidence about the code]".to_owned();
    }
    // "New" needs an earlier pass. Earlier failures are counted whatever
    // their message: the same failure is often captured with more or less
    // detail by different runners (round 6).
    // Quiet output shows failures only: no pass here is not "never passed".
    const QUIET: &str = "passes are not visible in this suite's output";
    if c.first_seen {
        parts.push("first time seen: no history yet".to_owned());
        if c.passes_unseen {
            parts.push(QUIET.to_owned());
        }
    } else if c.failed_before > 0 {
        parts.push(format!("failed {}x before", c.failed_before));
        if c.passes_unseen && !c.passed_before {
            parts.push(QUIET.to_owned());
        }
    } else if c.passed_before && !c.flaky {
        // Thin evidence is said (round 12: "new failure" after one pass
        // sent the agent after its own fix).
        parts.push(match c.passes_before {
            0 | 1 => "one earlier pass: too little history to call this new or flaky".to_owned(),
            _ => "new failure".to_owned(),
        });
    } else if c.passes_unseen && !c.flaky {
        parts.push(QUIET.to_owned());
    } else if !c.flaky {
        parts.push("has not passed yet".to_owned());
    }
    if !c.env_dependent.is_empty() {
        parts.push(format!(
            "passed on this code with a different environment ({}): environment-dependent, not flaky",
            c.env_dependent.join(", ")
        ));
    } else if c.failing_now {
        // Whatever its past: it fails every time now (round 9).
        parts.push("failing now: more failures in a row than its flakiness explains".to_owned());
    } else if c.flaky {
        parts.push("FLAKY".to_owned());
    } else if c.suite_passed_on_same_code {
        parts.push("likely FLAKY: suite passed on this exact code before".to_owned());
    }
    if let Some(code) = &c.last_passed_code {
        parts.push(format!("last passed at {code}"));
    }
    format!(" [{}]", parts.join(", "))
}

/// The counts line of `prova history <test>`.
fn stats_counts(s: &prova_core::analysis::TestStats) -> String {
    // Passes that were not visible make a rate meaningless: counts only.
    let failed = if s.passes_unseen > 0 {
        format!("{} failed", s.failures)
    } else {
        format!("{} failed ({:.0}%)", s.failures, s.failure_rate * 100.0)
    };
    format!(
        "{} runs with a result, {failed}, {} pass/fail switches, {} passed on retry, both passed and failed on {} code version(s) within one suite{}",
        s.runs,
        s.transitions,
        s.passed_on_retry,
        s.flips_on_same_code,
        if s.flaky { "  => FLAKY" } else { "" }
    )
}

pub fn test_stats(s: &prova_core::analysis::TestStats) {
    let command = s.suite_command.as_deref().map_or(String::new(), |c| {
        let c = clean(c);
        match c.char_indices().nth(60) {
            Some((i, _)) => format!(": {}...", &c[..i]),
            None => format!(": {c}"),
        }
    });
    println!(
        "{}  (suite {}{command})",
        named(&s.display, s.place.as_deref()),
        s.suite
    );
    println!("{}", stats_counts(s));
    if s.passes_unseen > 0 {
        println!(
            "passes are not visible in {} of these {} run(s) (quiet output records failures only), so no failure rate is given",
            s.passes_unseen, s.runs
        );
    }
    if s.failing_now {
        println!("failing now: more failures in a row than its flakiness explains");
    }
    if let (Some(p50), Some(p95)) = (s.p50_ms, s.p95_ms) {
        let show = |ms: u64| {
            if ms == 0 {
                "<1ms".to_owned()
            } else {
                format!("{ms}ms")
            }
        };
        println!("duration p50 {}  p95 {}", show(p50), show(p95));
    } else if s.runs > 0 {
        println!("duration unknown: no run recorded one");
    }
    if let Some(size) = &s.size {
        println!("size: {}", clean(&size.label));
    }
    // Skips (another test's `--select` run) say nothing about this test:
    // count them instead of listing them (round 7).
    let skipped = s
        .recent
        .iter()
        .filter(|r| r.outcome == Outcome::Skipped)
        .count();
    let shown: Vec<_> = s
        .recent
        .iter()
        .filter(|r| r.outcome != Outcome::Skipped)
        .collect();
    if skipped > 0 {
        println!(
            "  ({skipped} skipped attempts not listed: the test was ignored, or the run selected other tests)"
        );
    }
    for r in shown.iter().take(15) {
        let retry = if r.attempts > 1 {
            format!(" ({} attempts)", r.attempts)
        } else {
            String::new()
        };
        let msg = r
            .message
            .as_deref()
            .map(|m| format!("  {}", clean(&first_lines(m, 1))))
            .unwrap_or_default();
        println!(
            "  {}  {:7}  {}{}{}",
            r.run,
            r.outcome.as_str(),
            r.code,
            retry,
            msg
        );
    }
    if shown.len() > 15 {
        println!("  ... {} more (`--json` lists all)", shown.len() - 15);
    }
    // A test running when a run was cut short has no result there, and may
    // be why it was cut short (round 17).
    if !s.cut_short.is_empty() {
        let runs: Vec<String> = s
            .cut_short
            .iter()
            .map(|c| format!("{} ({})", c.run, c.status))
            .collect();
        println!(
            "  running when {} run(s) were cut short, with no result: {}",
            s.cut_short.len(),
            runs.join(", ")
        );
    }
}

fn first_lines(m: &str, n: usize) -> String {
    let lines: Vec<&str> = m.lines().filter(|l| !l.trim().is_empty()).take(n).collect();
    lines.join(" / ")
}

fn history_line(h: &serde_json::Value) -> String {
    let n = h["previous_runs"].as_u64().unwrap_or(0);
    // Same suite and same selection: a `--select` run is compared only
    // with runs of the same selection.
    let mut parts = vec![format!(
        "{} earlier finished run{} of this suite{}",
        if n == 0 {
            "no".to_owned()
        } else {
            n.to_string()
        },
        if n == 1 { "" } else { "s" },
        if h["selection"].is_string() {
            " with this selection"
        } else {
            // Runs with --select are compared only with each other.
            " (full runs)"
        }
    )];
    let cut = h["cut_short_runs"].as_u64().unwrap_or(0);
    if cut > 0 {
        parts[0].push_str(&format!(", plus {cut} cancelled or aborted"));
    }
    match h["last_passed"].as_object() {
        Some(p) => parts.push(format!(
            "last green: run {} at {}{}",
            p["run"].as_str().unwrap_or(""),
            p["code"].as_str().unwrap_or(""),
            // The pass of this worktree says nothing more; another
            // worktree's is named as such (ADR 0040 section 4).
            match p["from"].as_str() {
                Some("this worktree") | None => "",
                Some("same commit of another worktree") => {
                    " (of another worktree, at the same commit)"
                }
                Some(_) => " (of another worktree, at an ancestor of this commit)",
            }
        )),
        None if h["other_worktree_pass"].is_string() => parts.push(format!(
            "no pass in this worktree, and the last green of another worktree (run {}) is not an ancestor of this commit",
            h["other_worktree_pass"].as_str().unwrap_or("")
        )),
        // "None of them passed" about zero runs reads as a verdict (round 9).
        None if n > 0 => parts.push(match h["passes_with_warnings"].as_u64().unwrap_or(0) {
                0 if h["set_aside_passes"].as_array().is_some_and(|a| !a.is_empty()) => {
                    let a = h["set_aside_passes"].as_array().map(Vec::as_slice).unwrap_or_default();
                    format!(
                        "none passed with every test passing; {} passed with quarantined failures set aside (last: run {})",
                        a.len(),
                        a[0].as_str().unwrap_or("?")
                    )
                }
                0 => "none of them passed".into(),
                // (round 12: "none of them passed; on this exact code: passed?")
                u => format!("no last green: {u} passed with warnings (stale results or a known flaky test: `prova status <run>` says why)"),
        }),
        None => {}
    }
    let seen = h["same_failure_seen"].as_u64().unwrap_or(0);
    if seen > 0 {
        parts.push(format!(
            "same failure seen {seen}x (first {})",
            h["same_failure_first_run"].as_str().unwrap_or("?")
        ));
    }
    if let Some(o) = h["same_code_outcomes"].as_array()
        && !o.is_empty()
    {
        parts.push(format!(
            "on this exact code: {}",
            o.iter()
                .filter_map(|v| v.as_str())
                // `passed?` is the compact JSON form of a pass with a warning.
                .map(|v| if v == "passed?" {
                    "passed (with a warning)"
                } else {
                    v
                })
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    parts.join("; ")
}

/// The status of a run blocked on a file lock (ADR 0040 section 2).
fn waiting_line(w: &prova_core::engine::LockWaiting) -> String {
    let holder = match (w.holder_pid, &w.holder_command) {
        (Some(p), Some(c)) => format!("lock held by pid {p} ({})", clean(c)),
        (Some(p), None) => format!("lock held by pid {p}"),
        (None, _) => "lock held by a process prova cannot identify".to_owned(),
    };
    format!(
        "waiting: {holder}, for {}; the stall and kill clocks are paused: keep waiting",
        format_duration(std::time::Duration::from_millis(w.waited_ms))
    )
}

fn next(s: &Summary, until: Option<prova_core::engine::Until>) -> String {
    match s.reason {
        WaitReason::Running if until == Some(prova_core::engine::Until::Done) => {
            format!("prova wait {} --until done", s.run)
        }
        WaitReason::Running => format!("prova wait {} --after {}", s.run, s.last_seq),
        // Every failure so far is a known flaky test: there is nothing to
        // fix yet; keep watching for a real one (round 8).
        // A stalled run is hung, whatever failed before: nothing to keep
        // watching (round 18).
        WaitReason::Failure if s.stalled_ms.is_some() => format!(
            "prova cancel {}  (or `prova wait {} --after {}` if it is expected)",
            s.run, s.run, s.last_seq
        ),
        WaitReason::Failure if all_known_flaky(s) => format!(
            "only known flaky test(s) failed so far: `prova wait {} --after {}` to keep watching for a real failure",
            s.run, s.last_seq
        ),
        WaitReason::Failure => format!(
            "fix and rerun, or `prova cancel {}`; `prova wait {} --after {}` to keep watching",
            s.run, s.run, s.last_seq
        ),
        // The run is still going and has no verdict: the wait command comes
        // first (ADR 0040 section 1), the way out of a real hang second.
        WaitReason::Stall | WaitReason::Slow => format!(
            "prova wait {} --after {}  (still running; `prova cancel {}` if it is hung)",
            s.run, s.last_seq, s.run
        ),
        WaitReason::Done
            if s.outcome == Some(Outcome::Passed)
                && (!s.warnings.is_empty() || !s.flaky_passed.is_empty()) =>
        {
            // Passed, with something to read (round 13).
            "done; the exit code passed it, read the warnings above".into()
        }
        WaitReason::Done if s.outcome == Some(Outcome::Passed) => "done".into(),
        WaitReason::Done if all_known_flaky(s) => {
            // The test's own name, not a placeholder (round 10).
            let t = s
                .failures
                .first()
                .map(|f| clean(&f.test))
                .unwrap_or_default();
            let confirm = if s.suite.starts_with("cmd:") {
                format!("`prova history {t}`")
            } else if s.can_select {
                format!("`prova run {} --select '{t}' --repeat 5`", s.suite)
            } else {
                // `make` cannot select (round 13: the suggestion failed).
                format!("`prova run {} --repeat 5`", s.suite)
            };
            format!(
                "only known flaky test(s) failed: confirm with {confirm}, and report them; nothing else failed"
            )
        }
        WaitReason::Done => format!("prova output {} --tail 200", s.run),
    }
}

/// Every failure shown is a test history already knows as flaky.
fn all_known_flaky(s: &Summary) -> bool {
    // Not when the run failed for another reason too (a crash, round 10).
    s.detail.is_none()
        && !s.failures.is_empty()
        && s.failures.len()
            == (s.counts.failed + s.counts.errored + s.counts.subtests_failed) as usize
        && s.failures.iter().all(|f| {
            f.context
                .as_ref()
                .is_some_and(|c| c.flaky && !c.run_cut_short)
        })
}

/// One stderr line while a long wait goes on (ADR 0019): the run is alive.
/// One status line for a person watching a run in a terminal: elapsed
/// time and counts, the test running now, or, when prova sees no tests
/// (an opaque `make test`), the command's last line of output.
pub fn live_line(s: &Summary, last_output: Option<&str>, width: usize) -> String {
    let c = &s.counts;
    let elapsed = format_duration(std::time::Duration::from_millis(s.elapsed_ms));
    let seen = c.passed + c.failed + c.errored + c.skipped;
    let mut line = if seen > 0 || !s.running.is_empty() {
        let mut l = format!("{elapsed}  {} passed", c.passed);
        if c.failed + c.errored > 0 {
            l.push_str(&format!("  {} failed", c.failed + c.errored));
        }
        if c.skipped > 0 {
            l.push_str(&format!("  {} skipped", c.skipped));
        }
        if let Some(t) = s.running.first() {
            l.push_str(&format!("  running {}", clean(t)));
        }
        l
    } else {
        match last_output.map(str::trim).filter(|o| !o.is_empty()) {
            Some(o) => format!("{elapsed}  {}", clean(o)),
            None => format!("{elapsed}  running `{}`", clean(&s.command)),
        }
    };
    if line.chars().count() > width {
        line = line
            .chars()
            .take(width.saturating_sub(1))
            .collect::<String>()
            + "…";
    }
    line
}

/// The live status line: redrawn in place on a terminal, never written
/// anywhere else (agents and CI read a log, where it would be noise).
pub struct Live {
    on: bool,
    shown: bool,
    width: usize,
}

impl Live {
    pub fn new() -> Self {
        use std::io::IsTerminal;
        let on =
            std::io::stderr().is_terminal() && std::env::var("TERM").map_or(true, |t| t != "dumb");
        let width = std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(100)
            .clamp(20, 240)
            - 1;
        Live {
            on,
            shown: false,
            width,
        }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    pub fn show(&mut self, s: &Summary, last_output: Option<&str>) {
        if self.on {
            eprint!("\r\x1b[2K{}", live_line(s, last_output, self.width));
            self.shown = true;
        }
    }

    /// Erases the line before anything else is printed.
    pub fn clear(&mut self) {
        if self.shown {
            eprint!("\r\x1b[2K");
            self.shown = false;
        }
    }
}

impl Default for Live {
    fn default() -> Self {
        Self::new()
    }
}

pub fn heartbeat(s: &Summary) {
    let c = &s.counts;
    let mut line = format!(
        "... {}: {} passed, {} failed, {} skipped",
        format_duration(std::time::Duration::from_millis(s.elapsed_ms)),
        c.passed,
        c.failed + c.errored,
        c.skipped
    );
    if !s.running.is_empty() {
        // Logs are read too: a 3000-character test name made a 3000-character
        // line (round 12).
        let names: Vec<String> = s
            .running
            .iter()
            .take(3)
            .map(|t| {
                let c = clean(t);
                if c.chars().count() > 100 {
                    c.chars().take(99).collect::<String>() + "…"
                } else {
                    c
                }
            })
            .collect();
        line.push_str(&format!("; running now: {}", names.join(", ")));
    }
    eprintln!("{line}");
}

/// The word a failing test is listed under: an errored test (a setup error,
/// a crash) is not a failed assertion, and a test cut off by the end of the
/// run is neither (rounds 5 and 17).
fn failure_tag(outcome: Outcome, message: Option<&str>) -> &'static str {
    match (outcome, message) {
        (Outcome::Errored, Some(m)) if m.starts_with("test did not finish") => "UNFINISHED",
        (Outcome::Errored, _) => "ERROR",
        _ => "FAIL",
    }
}

/// The live line of each failure not shown yet.
pub fn progress_failures(s: &Summary, reported: &mut std::collections::BTreeSet<String>) {
    for f in &s.failures {
        let name = failure_name(f);
        if reported.insert(name.clone()) {
            eprintln!(
                "{} {}{}",
                failure_tag(f.outcome, f.message.as_deref()),
                clean(&name),
                context(f)
            );
        }
    }
}

pub fn progress(s: &Summary, reported: &mut std::collections::BTreeSet<String>) {
    match s.reason {
        WaitReason::Failure => progress_failures(s, reported),
        WaitReason::Slow => {
            for t in &s.slow {
                if reported.insert(format!("slow:{}", named(&t.test, t.place.as_deref()))) {
                    eprintln!(
                        "SLOW {} (over its {} budget: {})",
                        named(&t.test, t.place.as_deref()),
                        format_duration(std::time::Duration::from_millis(t.budget_ms)),
                        budget_why(t)
                    );
                }
            }
        }
        WaitReason::Stall => {
            eprintln!(
                "stalled: no activity for {}",
                format_duration(std::time::Duration::from_millis(s.stalled_ms.unwrap_or(0)))
            );
        }
        _ => {}
    }
}

pub fn runs(rows: &[RunRow], json: bool) {
    if json {
        println!("{}", serde_json::to_string(rows).unwrap_or_default());
        return;
    }
    if rows.is_empty() {
        println!(
            "no runs yet in this repository; start one with `prova run -- <your test command>` (`prova status --all` lists every repository on this machine)"
        );
        return;
    }
    let mut marks = std::collections::BTreeSet::new();
    for r in rows {
        let outcome = match r.outcome {
            // Passed although the command failed: recorded before ADR 0034,
            // when quarantined failures were set aside (round 14).
            Some(Outcome::Passed) if r.exit_code.is_some_and(|c| c != 0) => "passed*",
            // A cancelled or killed run has no test outcome of its own:
            // "cancelled errored" read as a test error (round 13).
            _ if matches!(r.status, prova_core::model::Status::Cancelled) => "-",
            o => o.map(Outcome::as_str).unwrap_or("-"),
        };
        let dur = match (r.started_ms, r.ended_ms) {
            (Some(a), Some(b)) => {
                format_duration(std::time::Duration::from_millis(b.saturating_sub(a)))
            }
            // A running run: how long so far (round 8 showed "-").
            (Some(a), None) => format!(
                "{}+",
                format_duration(std::time::Duration::from_millis(
                    prova_core::ids::now_ms().saturating_sub(a)
                ))
            ),
            _ => "-".into(),
        };
        // A `--select` run is not a full run of the suite: say so (round 7).
        let sel = r.spec["selection"]
            .as_str()
            .map(|x| format!("  --select {}", clean(x)))
            .unwrap_or_default();
        if outcome.ends_with(['?', '*']) {
            marks.insert(outcome);
        }
        println!(
            "{}  {:9}  {:7}  {:>7}  {}{sel}",
            r.id,
            r.status.as_str(),
            outcome,
            dur,
            r.suite
        );
    }
    // The marks are explained where they appear (round 14).
    for m in marks {
        println!("{m}: passed with quarantined tests failing, set aside (`prova status <run>`)");
    }
}

pub fn exp_progress(r: &prova_core::experiment::Report) {
    if let Some(c) = &r.comparison {
        // Extended past its target, the count is out of the maximum (round
        // 16: "7/5 baseline").
        let target = if c.baseline_trials.max(c.candidate_trials) > c.target_trials {
            c.max_trials
        } else {
            c.target_trials
        };
        eprintln!(
            "{} vs {}: {}/{target} baseline, {}/{target} candidate trials{}",
            c.candidate,
            c.baseline,
            c.baseline_trials,
            c.candidate_trials,
            if target != c.target_trials {
                " (extended)"
            } else {
                ""
            }
        );
    }
}

/// A comparison's state in one line: verdict or state, arms, trials, time.
fn comparison_head(c: &prova_core::experiment::ComparisonReport) -> String {
    let head = match (c.status.as_str(), c.verdict.as_deref()) {
        ("decided", Some(v)) => v.to_uppercase(),
        (s, _) => s.to_uppercase(),
    };
    format!(
        "{head}  {} vs {}  ({} + {} trials{}, target {} per arm, max {}{} {})",
        c.candidate,
        c.baseline,
        c.baseline_trials,
        c.candidate_trials,
        failed_note(c.left_out.failed),
        c.target_trials,
        c.max_trials,
        if c.status == "running" {
            "; running for"
        } else {
            ", took"
        },
        format_duration(std::time::Duration::from_millis(c.elapsed_ms))
    )
}

/// A relative change as a signed percentage (never "-0.0%").
fn pct(v: f64) -> String {
    let p = (v * 1000.0).round() / 10.0;
    format!("{:+.1}%", if p == 0.0 { 0.0 } else { p })
}

/// Columns padded to their widest cell, two spaces apart, indented.
fn print_columns(rows: &[Vec<String>]) {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width: Vec<usize> = (0..cols)
        .map(|i| {
            rows.iter()
                .filter_map(|r| r.get(i))
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    for r in rows {
        let mut line = String::from(" ");
        for (i, cell) in r.iter().enumerate() {
            line.push(' ');
            line.push_str(cell);
            if i + 1 < r.len() {
                line.push_str(&" ".repeat(width[i] - cell.chars().count() + 1));
            }
        }
        println!("{}", line.trim_end());
    }
}

/// "better" or "worse" for a metric with a direction that moved, unless a
/// test says the move is noise: p (adjusted, when it is) of at least 0.05,
/// or an interval of the change that holds 0 (RC 0.3.8: a guardrail at
/// p=0.39 read "better").
fn direction(m: &prova_core::exp_view::MetricRow) -> Option<&'static str> {
    let better = m.better?;
    // Only a test judges a direction: on a running, cancelled or failed
    // comparison "better" read as a finding (RC 0.3.8 candidates 2 and 4:
    // "-0.4% worse" on identical replays, "-0.9% better" on 1 + 2 trials).
    m.test.as_ref()?;
    // Once tested, the sign of the test's estimate (the verdict's number).
    let d = m.test.as_ref().and_then(|t| t.estimate).or(m.difference)?;
    if d == 0.0 {
        return None;
    }
    if let Some(t) = &m.test {
        // The p the verdict used: Holm-adjusted for the primary metric.
        let noise = t.p_adjusted.unwrap_or(t.p) >= 0.05
            || t.change_ci.is_some_and(|(lo, hi)| lo <= 0.0 && hi >= 0.0);
        if noise {
            return None;
        }
    }
    let good = (d < 0.0) == (better == prova_core::experiment::Better::Lower);
    Some(if good { "better" } else { "worse" })
}

/// Every metric of a comparison (ADR 0039): role, medians, change, and the
/// test once decided; descriptive only before.
fn metric_table(c: &prova_core::experiment::ComparisonReport) {
    use prova_core::exp_view::{Role, human};
    if c.metrics.is_empty() {
        return;
    }
    let state = match c.status.as_str() {
        "decided" => "",
        "running" => " so far (descriptive, no test until the verdict)",
        "cancelled" => ", cancelled, no verdict (descriptive, no test)",
        _ => ", failed, no verdict (descriptive, no test)",
    };
    println!(
        "metrics of {} vs {}{state}; left out: {} warmup, {} failed trials",
        c.candidate, c.baseline, c.left_out.warmup, c.left_out.failed
    );
    let (nb, nc) = c
        .metrics
        .first()
        .map_or((0, 0), |m| (m.n_baseline, m.n_candidate));
    let decided = c.status == "decided";
    let mut rows = vec![vec![
        "metric".to_owned(),
        "role".to_owned(),
        format!("{} (n={nb})", c.baseline),
        format!("{} (n={nc})", c.candidate),
        "change".to_owned(),
    ]];
    if decided {
        rows[0].push("test: estimate [interval], p".to_owned());
    }
    for m in &c.metrics {
        let unit = m.unit.as_deref();
        let cell = |v: Option<f64>, n: usize, header_n: usize| match v {
            None => "-".to_owned(),
            Some(v) if n != header_n => format!("{} (n={n})", human(v, unit)),
            Some(v) => human(v, unit),
        };
        let role = match m.role {
            Role::Primary => "primary",
            Role::Guardrail => "guardrail",
            Role::Secondary => "secondary",
        };
        // The change of medians, always: the number the medians beside it
        // give (ADR 0039 §1). The test's estimate and interval, which the
        // verdict gives, go in the test column (RC 0.3.8 candidate 2: an
        // estimate of +1.5% beside medians 3.770 s -> 4.520 s read wrong).
        let word = direction(m);
        let change = match (m.change, m.difference) {
            (Some(c), _) => pct(c),
            // A baseline median of 0 has no relative change: the difference.
            (None, Some(d)) => format!(
                "{}{} from 0",
                if d > 0.0 { "+" } else { "" },
                human(d, unit)
            ),
            (None, None) => "-".to_owned(),
        };
        let mut row = vec![
            m.metric.clone(),
            role.to_owned(),
            cell(m.baseline_median, m.n_baseline, nb),
            cell(m.candidate_median, m.n_candidate, nc),
            change,
        ];
        if decided {
            row.push(match &m.test {
                Some(t) => {
                    let mut parts = Vec::new();
                    let mut est = match (t.estimate, t.change_ci) {
                        (Some(e), Some((lo, hi))) => {
                            format!("{} [{}, {}]", pct(e), pct(lo), pct(hi))
                        }
                        _ => String::new(),
                    };
                    if let Some(w) = word {
                        if !est.is_empty() {
                            est.push(' ');
                        }
                        est.push_str(w);
                    }
                    if !est.is_empty() {
                        parts.push(est);
                    }
                    parts.push(match t.p_adjusted {
                        Some(a) if t.in_verdict && (a - t.p).abs() > 1e-12 => {
                            format!("p={:.4}, adjusted {a:.4}", t.p)
                        }
                        _ => format!("p={:.4}", t.p),
                    });
                    if !t.in_verdict {
                        parts.push("not in the verdict".to_owned());
                    }
                    parts.join(", ")
                }
                None => "untested (fewer than 2 per arm)".to_owned(),
            });
        }
        rows.push(row);
    }
    print_columns(&rows);
}

/// `exp wait` (and a timed-out `exp run`): while the comparison runs, its
/// state and `next:` only (ADR 0039 §6); the full report once it ended.
pub fn experiment_wait(
    r: &prova_core::experiment::Report,
    json: bool,
    running_next: Option<String>,
) {
    match &r.comparison {
        Some(c) if c.status == "running" && !json => {
            println!("{}", comparison_head(c));
            println!(
                "next: {}   (exit 5: still running; numbers so far: prova exp status {})",
                running_next.unwrap_or_else(|| format!("prova exp wait {}", r.experiment)),
                r.experiment
            );
        }
        _ => experiment_with_next(r, json, false, running_next),
    }
}

/// `exp trials`: one row per trial with the chosen metrics as columns;
/// `others` are the metrics not shown, `since` the cursor asked for.
pub struct TrialsView<'a> {
    pub exp: &'a str,
    pub comparison: &'a str,
    pub baseline: &'a str,
    pub candidate: &'a str,
    pub status: &'a str,
    pub trials: &'a [prova_core::exp_export::ExportTrial],
    pub metrics: &'a [String],
    pub others: &'a [String],
    pub since: Option<u32>,
}

pub fn exp_trials(v: &TrialsView) {
    // Trial numbers restart with each comparison: name it, its arms by
    // their names, and keep it in the cursor (RC 0.3.8 candidate 3: an old
    // `--since 12` read "no trials yet" during the next comparison).
    println!(
        "trials of comparison {}: {} vs {}, {}",
        v.comparison, v.candidate, v.baseline, v.status
    );
    let mut rows = vec![
        ["seq", "arm", "kind", "state", "exit", "time"]
            .iter()
            .map(|s| s.to_string())
            .chain(v.metrics.iter().cloned())
            .collect::<Vec<_>>(),
    ];
    for t in v.trials {
        let mut row = vec![
            t.seq.to_string(),
            if t.arm == "baseline" {
                v.baseline
            } else {
                v.candidate
            }
            .to_owned(),
            if t.warmup { "warmup" } else { "scored" }.to_owned(),
            t.state.clone(),
            t.exit_code.map_or("-".to_owned(), |c| c.to_string()),
            format_duration(std::time::Duration::from_millis(
                (t.ended_ms - t.started_ms).max(0) as u64,
            )),
        ];
        for m in v.metrics {
            row.push(
                t.samples
                    .iter()
                    .find(|s| &s.metric == m)
                    .map_or("-".to_owned(), |s| {
                        prova_core::exp_view::human(s.value, s.unit.as_deref())
                    }),
            );
        }
        rows.push(row);
    }
    let running = v.status == "running";
    match (v.trials.is_empty(), v.since) {
        (true, Some(n)) if running => println!("no trials after {n} yet"),
        (true, Some(n)) => println!("no trials after {n}: the comparison has ended"),
        (true, None) => println!("no trials yet"),
        (false, _) => print_columns(&rows),
    }
    if !v.others.is_empty() {
        println!(
            "other metrics (--metrics a,b picks the columns): {}",
            v.others.join(", ")
        );
    }
    if running {
        // Polling keeps its cursor, also when nothing new came (review).
        let since = v
            .trials
            .last()
            .map(|t| t.seq)
            .or(v.since)
            .map_or(String::new(), |n| format!(" --since {n}"));
        println!(
            "next: prova exp trials {} --comparison {}{since}   (still running; medians so far: prova exp status {})",
            v.exp, v.comparison, v.exp
        );
    }
}

/// `s` cut to `max` characters with an ellipsis (the whole text is in JSON).
fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// `, N failed` when scored trials failed: the trial counts include them,
/// the metric table leaves them out (#153).
fn failed_note(failed: u32) -> String {
    if failed == 0 {
        String::new()
    } else {
        format!(", {failed} failed")
    }
}

/// The outliers of a decided comparison's primary metric, by arm, named by
/// trial when the result recorded which (#153; older results give counts).
fn outliers_line(
    p: &serde_json::Value,
    c: &prova_core::experiment::ComparisonReport,
    experiment: &str,
) -> Option<String> {
    let arm = |name: &str, key: &str| {
        let n = p[format!("outliers_{key}")].as_array().map_or(0, Vec::len);
        let trials: Vec<String> = p[format!("outlier_trials_{key}")]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_u64().map(|t| t.to_string()))
            .collect();
        let what = match (n, trials.len()) {
            (0, _) => "none".to_owned(),
            // A result stored before trials were recorded: the count.
            (n, t) if t != n => format!("{n} flagged"),
            (1, _) => format!("trial {}", trials[0]),
            _ => format!("trials {}", trials.join(", ")),
        };
        (n, format!("{name} {what}"))
    };
    let (nb, b) = arm(&c.baseline, "baseline");
    let (nc, k) = arm(&c.candidate, "candidate");
    (nb + nc > 0).then(|| {
        format!(
            "outliers flagged (kept) in {}: {b}, {k}; see prova exp trials {experiment}",
            p["metric"].as_str().unwrap_or("")
        )
    })
}

/// `exp list`: each experiment with its latest comparison.
pub fn exp_list(rows: &[prova_core::exp_view::ListRow], filtered: bool) {
    for e in rows {
        let latest = match &e.latest {
            None => "no comparison yet".to_owned(),
            Some(l) => {
                let state = match (l.status.as_str(), l.verdict.as_deref()) {
                    ("decided", Some(v)) => v.to_uppercase(),
                    (s, _) => s.to_uppercase(),
                };
                let change = match (l.change, l.difference) {
                    (Some(c), _) => pct(c),
                    (None, Some(d)) => format!(
                        "{}{} from 0",
                        if d > 0.0 { "+" } else { "" },
                        prova_core::exp_view::human(d, l.unit.as_deref())
                    ),
                    (None, None) => "-".to_owned(),
                };
                // Only a decided comparison has a test behind its change.
                let descriptive = match l.status.as_str() {
                    "decided" => "",
                    "running" => " so far (descriptive)",
                    _ => " (descriptive, no verdict)",
                };
                format!(
                    // Named as what it is: the verdict gives the test's
                    // estimate, which can differ (RC 0.3.8 candidate 3).
                    "{state} {} vs {} ({} + {} trials{}), {} median change {change}{descriptive}",
                    l.candidate,
                    l.baseline,
                    l.baseline_trials,
                    l.candidate_trials,
                    failed_note(l.failed_trials),
                    e.metric,
                )
            }
        };
        println!(
            "{}  best={}  {latest}  ({} decision{})  {}",
            e.experiment,
            e.best,
            e.decisions,
            if e.decisions == 1 { "" } else { "s" },
            shorten(&clean(&e.hypothesis), 60)
        );
    }
    if rows.is_empty() && filtered {
        println!("no experiment matches; next: prova exp list");
    } else if rows.is_empty() {
        println!("no experiments; next: prova exp new <name> --hypothesis \"...\" -- <workload>");
    }
}

/// What to do after this comparison's state: the `next:` command or advice.
fn exp_next(
    r: &prova_core::experiment::Report,
    c: &prova_core::experiment::ComparisonReport,
    running_next: Option<String>,
) -> String {
    match (c.status.as_str(), c.verdict.as_deref()) {
        ("running", _) => running_next
            .clone()
            .unwrap_or_else(|| format!("prova exp wait {}", r.experiment)),
        // A revalidation: the best, again, against the original baseline.
        ("decided", Some("accept"))
            if c.baseline == "baseline"
                && r.best == c.candidate
                && r.decisions
                    .iter()
                    .filter(|d| d.candidate == c.candidate)
                    .count()
                    > 1 =>
        {
            format!(
                "revalidated against the original baseline: report experiment {} and this verdict",
                r.experiment
            )
        }
        // Beat something other than the best: the best is unchanged.
        ("decided", Some("accept")) if c.baseline != r.best && c.candidate != r.best => {
            format!(
                "accepted against {}, not against the best: the best is still {}; compare with it: prova exp run {} --against {}",
                c.baseline, r.best, r.experiment, r.best
            )
        }
        ("decided", Some("accept"))
            if c.result.as_ref().is_some_and(|res| {
                res["reason"]
                    .as_str()
                    .is_some_and(|x| x.contains("a change this large is rarely real"))
            }) =>
        {
            format!(
                "read the candidate's diff before trusting this: a change this large usually means the code special-cases the benchmark or the workload changed; if so, put the best back: prova exp best {} <label> --reason \"...\"",
                r.experiment
            )
        }
        ("decided", Some("accept"))
            if r.protocol.oracle.is_none() && r.protocol.specs.is_empty() =>
        {
            format!(
                "it is the best now, but only its speed was checked: run the tests (or add an --oracle); if they fail, put the earlier best back with `prova exp best {} <label> --reason \"...\"`; then try the next idea, or `prova exp revalidate {}`",
                r.experiment, r.experiment
            )
        }
        ("decided", Some("accept")) => format!(
            "keep it; try the next idea, or `prova exp revalidate {}`",
            r.experiment
        ),
        ("decided", _) => format!(
            "discard it; record another candidate: prova exp candidate {}",
            r.experiment
        ),
        ("cancelled", _) => format!(
            "no verdict, it was cancelled; to measure it again: prova exp run {}",
            r.experiment
        ),
        _ => format!(
            "read what failed: {}",
            r.logs
                .clone()
                .unwrap_or_else(|| format!("prova exp log {}", r.experiment))
        ),
    }
}

/// The first line of every experiment report (ADR 0040 §1, §7): the verdict
/// or state, the arms, the trials and the comparison id.
fn exp_headline(
    r: &prova_core::experiment::Report,
    c: &prova_core::experiment::ComparisonReport,
) -> String {
    format!(
        "experiment {}  {}  comparison {}  best={}",
        r.experiment,
        comparison_head(c),
        c.id,
        r.best
    )
}

/// The reason of a decided comparison, with a warning on its own line, not
/// the end of a long reason (round 16: a 527288x "improvement" from
/// special-casing the benchmark's input was kept as the best).
fn print_reason(res: &serde_json::Value) {
    if let Some(reason) = res["reason"].as_str() {
        match reason.split_once("; warning: ") {
            Some((r, w)) => {
                println!("reason: {}", clean(r));
                println!("warning: {}", clean(w));
            }
            None => println!("reason: {}", clean(reason)),
        }
    }
}

pub fn experiment(r: &prova_core::experiment::Report, json: bool, verbose: bool) {
    experiment_with_next(r, json, verbose, None);
}

fn no_comparison_next(r: &prova_core::experiment::Report) -> String {
    match &r.pending_candidate {
        Some(c) => format!("prova exp run {} (candidate {c})", r.experiment),
        None => format!("prova exp candidate {}", r.experiment),
    }
}

/// The primary metric in one line; nothing before a trial has a sample.
fn primary_row(m: &prova_core::exp_view::MetricRow) -> Option<String> {
    if m.baseline_median.is_none() && m.candidate_median.is_none() {
        return None;
    }
    let unit = m.unit.as_deref();
    let side = |v: Option<f64>| v.map_or("-".to_owned(), |v| prova_core::exp_view::human(v, unit));
    Some(format!(
        "  {}: {} -> {} ({}){}",
        m.metric,
        side(m.baseline_median),
        side(m.candidate_median),
        m.change.map_or("-".to_owned(), pct),
        m.test.as_ref().map_or(String::new(), |t| format!(
            ", p={:.4}",
            t.p_adjusted.unwrap_or(t.p)
        ))
    ))
}

/// One experiment in a few lines, for `exp status A B C`: the headline, the
/// reason, the primary metric and `next:`.
pub fn experiment_brief(r: &prova_core::experiment::Report) {
    let Some(c) = &r.comparison else {
        println!(
            "experiment {}  no comparison yet  best={}",
            r.experiment, r.best
        );
        println!("next: {}", no_comparison_next(r));
        return;
    };
    println!("{}", exp_headline(r, c));
    if let Some(res) = &c.result {
        print_reason(res);
    }
    if let Some(row) = c
        .metrics
        .iter()
        .find(|m| m.role == prova_core::exp_view::Role::Primary)
        .and_then(primary_row)
    {
        println!("{row}");
    }
    // What a plain ACCEPT or REJECT would hide: the caveats, and the
    // guardrail that rejected or did not show it held, with its own line.
    let caveats: Vec<&str> = c
        .result
        .as_ref()
        .and_then(|res| res["caveats"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .collect();
    let reason = c
        .result
        .as_ref()
        .and_then(|res| res["reason"].as_str())
        .unwrap_or("");
    for m in c
        .metrics
        .iter()
        .filter(|m| m.role == prova_core::exp_view::Role::Guardrail)
    {
        let named = |text: &str| text.contains(&format!("guardrail {} ", m.metric));
        if (named(reason) || caveats.iter().any(|c| named(c)))
            && let Some(row) = primary_row(m)
        {
            println!("{row}");
        }
    }
    for caveat in caveats {
        println!("caveat: {}", clean(caveat));
    }
    println!("next: {}", exp_next(r, c, None));
}

/// `experiment`, with the `next:` of a comparison that is still running
/// replaced (a timed-out foreground wait hands over its own budget). The
/// order is fixed (ADR 0040 §1, §7): the headline with the verdict, then
/// failures, warnings and notes, the decision log, and `next:` last. The
/// hypothesis and the protocol come with `verbose` and stay in JSON.
pub fn experiment_with_next(
    r: &prova_core::experiment::Report,
    json: bool,
    verbose: bool,
    running_next: Option<String>,
) {
    if json {
        println!("{}", serde_json::to_string(r).unwrap_or_default());
        return;
    }
    match &r.comparison {
        Some(c) => println!("{}", exp_headline(r, c)),
        None => println!(
            "experiment {}  no comparison yet  best={}",
            r.experiment, r.best
        ),
    }
    if verbose {
        println!("hypothesis: {}", clean(&r.hypothesis));
        println!("{}", protocol_line(&r.protocol));
        println!("protocol hash: {}", r.protocol_hash);
    }
    // The current best, with how it became best, before the latest
    // comparison's details (which may be a later REJECT).
    if r.best != "baseline" {
        let how = r
            .decisions
            .iter()
            .rev()
            .find(|d| d.candidate == r.best && d.decision != "discard")
            .map(|d| {
                let why = clean(&d.reason);
                if d.decision == "reset" {
                    format!("set by hand: {why}")
                } else if r.comparison.as_ref().is_some_and(|c| c.id == d.comparison) {
                    // The verdict and the decision log below give the reason.
                    format!("ACCEPT, comparison {}", d.comparison)
                } else {
                    format!("ACCEPT, comparison {}: {why}", d.comparison)
                }
            })
            .unwrap_or_else(|| "accepted".to_owned());
        println!("best: {} ({how})", r.best);
    }
    if let Some(c) = &r.comparison {
        if let Some(res) = &c.result {
            print_reason(res);
            if let Some(spec) = res["specification"].as_str().filter(|s| *s != "violated") {
                println!("specification: {}", clean(spec));
            }
            for c in res["caveats"].as_array().into_iter().flatten() {
                println!("caveat: {}", clean(c.as_str().unwrap_or("")));
            }
        }
        metric_table(c);
        if let Some(res) = &c.result {
            let p = &res["primary"];
            if p.is_object() {
                // What the adjusted p accounts for (round 6).
                println!(
                    "p of {} adjusted for {} comparison(s) in this experiment's family for this metric, Holm{}",
                    p["metric"].as_str().unwrap_or(""),
                    res["comparisons_in_family"].as_u64().unwrap_or(1),
                    // A revalidation replicates a hypothesis: no new comparison (ADR 0032).
                    res["revalidates"].as_str().map_or(String::new(), |id| format!(
                        "; replication of comparison {id}: its p stands in for that one, no comparison added"
                    )),
                );
                if let Some(line) = outliers_line(p, c, &r.experiment) {
                    println!("{line}");
                }
            }
        }
    }
    if !r.decisions.is_empty() {
        // The latest few: the log grows with every candidate (round 7).
        let skip = r.decisions.len().saturating_sub(5);
        if skip > 0 {
            println!("decisions ({skip} earlier not shown; `--json` has all):");
        } else {
            println!("decisions:");
        }
        for d in r.decisions.iter().skip(skip) {
            println!(
                "  {:7} {}  {}",
                // Stored as `crash` (a contract); it means the comparison
                // could not run to a verdict, whatever the cause.
                match d.decision.as_str() {
                    "crash" => "failed",
                    other => other,
                },
                d.candidate,
                clean(&d.reason)
            );
        }
    }
    match &r.comparison {
        Some(c) => println!("next: {}", exp_next(r, c, running_next)),
        None => println!("no comparison yet; next: {}", no_comparison_next(r)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clean_strips_ansi_sequences() {
        assert_eq!(
            super::clean("\u{1b}[31m-   x\u{1b}(B\u{1b}[m done\u{7}"),
            "-   x done"
        );
    }
}

#[cfg(test)]
mod direction_tests {
    use prova_core::exp_view::{MetricRow, MetricTest, Role};
    use prova_core::experiment::Better;

    fn row(difference: f64, test: Option<MetricTest>) -> MetricRow {
        MetricRow {
            metric: "m".into(),
            unit: None,
            role: Role::Guardrail,
            better: Some(Better::Lower),
            n_baseline: 5,
            n_candidate: 5,
            baseline_median: Some(100.0),
            candidate_median: Some(100.0 + difference),
            baseline_mad: Some(1.0),
            candidate_mad: Some(1.0),
            change: Some(difference / 100.0),
            difference: Some(difference),
            test,
        }
    }

    fn test(p: f64, ci: Option<(f64, f64)>) -> MetricTest {
        MetricTest {
            p,
            p_adjusted: None,
            change_ci: ci,
            estimate: None,
            confidence: Some(0.95),
            in_verdict: true,
        }
    }

    /// Review of #168: a running comparison with no sample yet printed
    /// `wall_ms: - -> - (-)`.
    #[test]
    fn a_primary_without_samples_has_no_row() {
        let mut m = row(0.0, None);
        m.baseline_median = None;
        m.candidate_median = None;
        m.change = None;
        assert_eq!(super::primary_row(&m), None);
        assert!(super::primary_row(&row(5.0, None)).is_some());
    }

    /// RC 0.3.8 probe: a guardrail at p=0.39 whose interval holds 0 read
    /// "-0.7% [-1.8%, +0.8%] better".
    #[test]
    fn noise_gets_no_direction() {
        let d = |r: &MetricRow| super::direction(r);
        assert_eq!(d(&row(-0.7, Some(test(0.39, Some((-0.018, 0.008)))))), None);
        assert_eq!(d(&row(2.0, Some(test(0.3, None)))), None);
        assert_eq!(
            d(&row(-5.0, Some(test(0.01, Some((-0.06, -0.04)))))),
            Some("better")
        );
        assert_eq!(d(&row(5.0, Some(test(0.01, None)))), Some("worse"));
        // Raw p below 0.05 but Holm-adjusted above: inconclusive, no word.
        let mut adjusted = test(0.03, Some((-0.06, -0.04)));
        adjusted.p_adjusted = Some(0.09);
        assert_eq!(d(&row(-5.0, Some(adjusted))), None);
        // Before a verdict, no word: only a test judges a direction.
        assert_eq!(d(&row(-5.0, None)), None);
        assert_eq!(d(&row(0.0, None)), None);
        // Once tested the word follows the test's estimate, which it sits
        // beside, even where the medians moved the other way.
        let mut t = test(0.01, Some((-0.06, -0.01)));
        t.estimate = Some(-0.03);
        assert_eq!(d(&row(2.0, Some(t))), Some("better"));
    }
}

#[cfg(test)]
mod label_tests {
    use prova_core::analysis::FailureContext;
    use prova_core::engine::Failure;

    fn label(seen_before: usize, flaky: bool) -> String {
        label_after(seen_before, flaky, 5)
    }

    fn label_after(seen_before: usize, flaky: bool, passes_before: usize) -> String {
        super::context(&Failure {
            quarantined: false,
            test: "t".into(),
            place: None,
            outcome: prova_core::model::Outcome::Failed,
            message: None,
            context: Some(FailureContext {
                first_seen: false,
                seen_before,
                failed_before: seen_before,
                passed_before: true,
                passes_before,
                run_cut_short: false,
                flaky,
                last_passed_code: None,
                suite_passed_on_same_code: false,
                failing_now: false,
                env_dependent: vec![],
                passes_unseen: false,
            }),
        })
    }

    /// A quiet suite shows failures only: "failed 3x before" and "first time
    /// seen" say passes are not visible, not only "has not passed yet"
    /// (review of PR 128).
    #[test]
    fn a_quiet_suite_says_its_passes_are_not_visible() {
        let quiet = |failed_before: usize, first_seen: bool| {
            super::context(&Failure {
                quarantined: false,
                test: "t".into(),
                place: None,
                outcome: prova_core::model::Outcome::Failed,
                message: None,
                context: Some(FailureContext {
                    first_seen,
                    seen_before: failed_before,
                    failed_before,
                    passed_before: false,
                    passes_before: 0,
                    run_cut_short: false,
                    flaky: false,
                    last_passed_code: None,
                    suite_passed_on_same_code: false,
                    failing_now: false,
                    env_dependent: vec![],
                    passes_unseen: true,
                }),
            })
        };
        let note = "passes are not visible in this suite's output";
        assert_eq!(quiet(3, false), format!(" [failed 3x before, {note}]"));
        assert_eq!(
            quiet(0, true),
            format!(" [first time seen: no history yet, {note}]")
        );
        assert_eq!(quiet(0, false), format!(" [{note}]"));
    }

    /// Round 17: the live line of an errored test (a setup error) says ERROR.
    /// `prova history` of a quiet suite: only failures are recorded, so
    /// "1 failed (100%)" would read as a rate. Counts only (review of PR 128).
    #[test]
    fn a_quiet_suite_history_has_no_failure_percentage() {
        let mut s = prova_core::analysis::TestStats {
            runs: 1,
            failures: 1,
            failure_rate: 1.0,
            ..Default::default()
        };
        assert!(super::stats_counts(&s).contains("1 failed (100%)"));
        s.passes_unseen = 1;
        let line = super::stats_counts(&s);
        assert!(line.contains("1 failed,"), "{line}");
        assert!(!line.contains('%'), "{line}");
    }

    #[test]
    fn an_errored_test_is_listed_as_an_error_live() {
        use prova_core::model::Outcome;
        assert_eq!(
            super::failure_tag(Outcome::Errored, Some("setup broke")),
            "ERROR"
        );
        assert_eq!(super::failure_tag(Outcome::Failed, None), "FAIL");
        assert_eq!(
            super::failure_tag(Outcome::Errored, Some("test did not finish before the end")),
            "UNFINISHED"
        );
    }

    /// Usability round 3: "[new failure, FLAKY]" contradicted itself.
    #[test]
    fn a_flaky_test_is_not_a_new_failure() {
        assert_eq!(label(0, true), " [FLAKY]");
        assert_eq!(label(0, false), " [new failure]");
        // Round 12: one earlier pass is thin evidence, and is said.
        assert_eq!(
            label_after(0, false, 1),
            " [one earlier pass: too little history to call this new or flaky]"
        );
        assert_eq!(label(2, true), " [failed 2x before, FLAKY]");
        let mut first = super::context(&Failure {
            quarantined: false,
            test: "t".into(),
            place: None,
            outcome: prova_core::model::Outcome::Failed,
            message: None,
            context: Some(FailureContext {
                failed_before: 0,
                passed_before: false,
                passes_before: 0,
                run_cut_short: false,
                first_seen: true,
                seen_before: 0,
                flaky: false,
                last_passed_code: None,
                suite_passed_on_same_code: false,
                failing_now: false,
                env_dependent: vec![],
                passes_unseen: false,
            }),
        });
        assert_eq!(first, " [first time seen: no history yet]");
        first.clear();
        let never = super::context(&Failure {
            quarantined: false,
            test: "t".into(),
            place: None,
            outcome: prova_core::model::Outcome::Failed,
            message: None,
            context: Some(FailureContext {
                first_seen: false,
                seen_before: 0,
                failed_before: 0,
                passed_before: false,
                passes_before: 0,
                run_cut_short: false,
                flaky: false,
                last_passed_code: None,
                suite_passed_on_same_code: false,
                failing_now: false,
                env_dependent: vec![],
                passes_unseen: false,
            }),
        });
        assert_eq!(never, " [has not passed yet]", "never passed: not new");
    }
}

/// The protocol in one line, so a change is never silent.
pub fn protocol_line(p: &prova_core::experiment::Protocol) -> String {
    let mut s = format!(
        "protocol: metric {} ({} is better), min effect {:.1}%, trials {}..{} (min {}), warmup {}",
        p.metric,
        if p.better == prova_core::experiment::Better::Lower {
            "lower"
        } else {
            "higher"
        },
        p.min_effect * 100.0,
        p.trials,
        p.max_trials,
        p.min_trials,
        p.warmup
    );
    if !p.specs.is_empty() {
        let names: Vec<&str> = p.specs.iter().map(|f| f.path.as_str()).collect();
        s.push_str(&format!("; spec {}", names.join(", ")));
    }
    if p.scope_only {
        s.push_str(&format!(
            "; candidates may change only {}",
            p.scope.join(", ")
        ));
    } else if p.scope.is_empty() {
        s.push_str(&format!("; candidates may not change {PROTECTED}"));
    } else {
        s.push_str(&format!(
            "; candidates may not change {PROTECTED}, except {}",
            p.scope.join(", ")
        ));
    }
    match &p.oracle {
        Some(o) => s.push_str(&format!("; oracle `{o}`")),
        None if !p.specs.is_empty() => s.push_str("; no oracle"),
        None => {}
    }
    s
}

#[cfg(test)]
mod live_tests {
    use prova_core::engine::{Counts, Summary, WaitReason};
    use prova_core::model::{Level, Status};

    fn summary(passed: u64, failed: u64, running: &[&str]) -> Summary {
        Summary {
            can_select: false,
            run: "r".into(),
            suite: "s".into(),
            command: "make test".into(),
            raw_command: "make test".into(),
            reason: WaitReason::Running,
            status: Status::Running,
            outcome: None,
            level: Level::Opaque,
            with_result_files: false,
            last_seq: 0,
            elapsed_ms: 12_000,
            counts: Counts {
                passed,
                failed,
                ..Counts::default()
            },
            running: running.iter().map(|s| (*s).to_owned()).collect(),
            running_for_ms: vec![],
            skipped_tests: vec![],
            not_reported: vec![],
            selection: None,
            framework: None,
            failures: vec![],
            stalled_ms: None,
            waiting: None,
            lock_waited_ms: 0,
            slow: vec![],
            exit_code: None,
            detail: None,
            leaked: vec![],
            notes: vec![],
            warnings: vec![],
            output_tail: vec![],
            code: String::new(),
            fingerprint: None,
            store: String::new(),
            flaky_passed: vec![],
            history: None,
            quarantined: vec![],
            slowest: vec![],
        }
    }

    /// Round 18: a stalled run that had also failed a known flaky test was
    /// told "only known flaky test(s) failed so far ... keep watching": the
    /// stall comes first, the run is hung.
    #[test]
    fn a_stalled_run_is_never_told_to_keep_watching_for_flaky_failures() {
        let mut s = summary(3, 1, &[]);
        s.reason = WaitReason::Failure;
        s.stalled_ms = Some(20_000);
        let n = super::next(&s, None);
        assert!(n.starts_with("prova cancel r"), "{n}");
        assert!(!n.contains("flaky"), "{n}");
    }

    #[test]
    fn the_live_line_shows_counts_and_the_running_test() {
        let l = super::live_line(&summary(37, 1, &["calc::divides"]), None, 100);
        assert_eq!(l, "12.0s  37 passed  1 failed  running calc::divides");
    }

    /// A 50 s `prova run -- make test` that passed showed nothing until the
    /// end: with no tests seen, the command's own last line moves instead.
    #[test]
    fn an_opaque_run_shows_its_last_output() {
        let s = summary(0, 0, &[]);
        assert_eq!(
            super::live_line(&s, Some("  CC  src/parser.o\u{1b}[0m"), 100),
            "12.0s  CC  src/parser.o"
        );
        assert_eq!(
            super::live_line(&s, None, 100),
            "12.0s  running `make test`"
        );
        let long = super::live_line(&s, Some(&"x".repeat(300)), 40);
        assert_eq!(long.chars().count(), 40);
        assert!(long.ends_with('…'));
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    /// Round 15: "3x its usual time" for a test whose usual time is 0 ms.
    #[test]
    fn the_minimum_budget_is_named_as_such() {
        let t = |ms| prova_core::engine::SlowTest {
            test: "t".into(),
            place: None,
            elapsed_ms: 2000,
            budget_ms: ms,
            budget_from: prova_core::model::BudgetFrom::History,
        };
        assert_eq!(
            budget_why(&t(1000)),
            "the 1 s minimum; it usually takes far less"
        );
        assert_eq!(budget_why(&t(4500)), "3x its usual time");
    }
}
