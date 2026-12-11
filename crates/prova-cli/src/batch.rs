//! Several suites as one intent (ADR 0040 section 3): `prova run a b c`
//! runs the suites one after another, prints one line per suite and the full
//! block only for those that did not pass, and exits with the worst code.
//! A batch is recorded, so `prova wait <batch>` continues it in its mode.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use prova_core::config::{self, Config};
use prova_core::engine::{self, NewRunRequest, Summary, WaitReason};
use prova_core::ids::{format_duration, new_batch_id};
use prova_core::model::{Outcome, Status};
use prova_core::store::{BatchRow, Store};

use crate::{UntilArg, exit, exit_code, render, until_name, wait_budget, wait_until};

/// What `prova run` flags apply to every suite of a batch, kept so a
/// continued batch runs the rest the same way.
#[derive(Default)]
pub struct Options {
    pub stall_after_ms: Option<u64>,
    pub kill_after_ms: Option<u64>,
    pub inject: Vec<String>,
    pub keep_output: bool,
}

impl Options {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "stall_after_ms": self.stall_after_ms,
            "kill_after_ms": self.kill_after_ms,
            "inject": self.inject,
            "keep_output": self.keep_output,
        })
    }

    fn from_json(v: &serde_json::Value) -> Options {
        Options {
            stall_after_ms: v["stall_after_ms"].as_u64(),
            kill_after_ms: v["kill_after_ms"].as_u64(),
            inject: v["inject"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            keep_output: v["keep_output"].as_bool().unwrap_or(false),
        }
    }
}

pub fn mode_name(u: UntilArg) -> &'static str {
    match u {
        UntilArg::FirstFailure => "first-failure",
        UntilArg::Stall => "stall",
        UntilArg::Done => "done",
    }
}

fn mode_of(name: &str) -> UntilArg {
    match name {
        "first-failure" => UntilArg::FirstFailure,
        "stall" => UntilArg::Stall,
        _ => UntilArg::Done,
    }
}

fn request(cfg: &Config, root: &Path, suite: &str, opts: &Options) -> Result<NewRunRequest> {
    let mut spec = cfg.run_spec(suite, None)?;
    if let Some(ms) = opts.stall_after_ms {
        spec.stall_after_ms = ms;
    }
    if let Some(ms) = opts.kill_after_ms {
        spec.kill_after_ms = ms;
    }
    for name in &opts.inject {
        if !spec.inject.contains(name) {
            spec.inject.push(name.clone());
        }
    }
    spec.keep_output |= opts.keep_output;
    prova_adapters::inject::validate(&spec.inject).map_err(|e| anyhow!(e))?;
    Ok(NewRunRequest {
        suite: suite.to_owned(),
        spec,
        cwd: root.to_path_buf(),
        extra_env: cfg.env.clone(),
    })
}

/// Records a batch of `suites` (all of them in `prova.toml`) and runs it.
pub fn start(
    store: &Store,
    root: &Path,
    cfg: &Config,
    suites: &[String],
    mode: UntilArg,
    opts: Options,
    wait: (Option<&str>, bool),
) -> Result<u8> {
    let (max_wait, json) = wait;
    // Every suite is checked before the first one starts: a typo in the
    // third name must not be found after two suites ran.
    for s in suites {
        request(cfg, root, s, &opts)?;
    }
    let id = new_batch_id();
    store.create_batch(
        &id,
        mode_name(mode),
        &opts.to_json(),
        &root.to_string_lossy(),
        suites,
    )?;
    let batch = store.batch(&id)?;
    drive(store, root, cfg, &batch, max_wait, json)
}

/// `prova wait <batch>`: waits for the suite running, then runs the rest,
/// in the mode the batch was started with and in the worktree it started in,
/// whichever worktree this is called from.
pub fn resume(
    store: &Store,
    root: &Path,
    id: &str,
    max_wait: Option<&str>,
    json: bool,
) -> Result<u8> {
    let batch = store.batch(id)?;
    let home = Path::new(&batch.root);
    if home == root {
        let cfg = config::load(root)?;
        return drive(store, home, &cfg, &batch, max_wait, json);
    }
    if !json {
        eprintln!(
            "prova: note: batch {} belongs to {}; its suites run there, not here",
            batch.id, batch.root
        );
    }
    if !home.is_dir() {
        anyhow::bail!(
            "batch {} was started in {}, which no longer exists: start it again with `prova run` there",
            batch.id,
            batch.root
        );
    }
    let theirs = Store::open(home)?;
    let cfg = config::load(home)?;
    drive(&theirs, home, &cfg, &batch, max_wait, json)
}

/// `prova status <batch>`: every suite as it is now, without waiting.
pub fn show(store: &Store, id: &str, json: bool) -> Result<u8> {
    let batch = store.batch(id)?;
    let mut rows: Vec<Row> = Vec::new();
    for (suite, run) in &batch.suites {
        let s = run.as_deref().map(|r| peek(store, r)).transpose()?;
        rows.push((suite.clone(), run.clone(), s));
    }
    let code = worst(
        rows.iter()
            .map(|(_, _, s)| s.as_ref().map_or(exit::RUNNING, exit_code)),
    );
    if json {
        print_json(&batch, &rows, code);
    } else {
        print_batch(&batch.id, mode_of(&batch.mode), &rows, None, code);
    }
    Ok(code)
}

fn print_json(batch: &BatchRow, results: &[Row], code: u8) {
    let suites: Vec<_> = results
        .iter()
        .map(|(suite, run, s)| serde_json::json!({ "suite": suite, "run": run, "summary": s }))
        .collect();
    let not_run: Vec<&str> = results
        .iter()
        .filter(|(_, _, s)| s.is_none())
        .map(|(n, _, _)| n.as_str())
        .collect();
    println!(
        "{}",
        serde_json::json!({
            "batch": batch.id, "mode": batch.mode, "exit": code,
            "suites": suites, "not_run": not_run,
        })
    );
}

/// A run seen as it is now, without waiting.
fn peek(store: &Store, id: &str) -> Result<Summary> {
    let row = store.run(id)?;
    let seq = store.last_seq(id)?;
    if row.status.is_terminal() {
        return Ok(engine::summarize(store, id, WaitReason::Done, seq)?);
    }
    let s = engine::summarize(store, id, WaitReason::Running, seq)?;
    if s.stalled_ms.is_some() {
        return Ok(engine::summarize(store, id, WaitReason::Stall, seq)?);
    }
    Ok(s)
}

/// A pass that needs no reading: verified, nothing set aside.
fn clean_pass(s: &Summary) -> bool {
    s.reason == WaitReason::Done
        && s.status == Status::Finished
        && s.outcome == Some(Outcome::Passed)
        && s.warnings.is_empty()
        && s.flaky_passed.is_empty()
}

/// The worst of these exit codes, most severe first: 4, 3, 1, 5, 0.
pub fn worst(codes: impl IntoIterator<Item = u8>) -> u8 {
    let codes: Vec<u8> = codes.into_iter().collect();
    [
        exit::INFRA,
        exit::STALLED_OR_KILLED,
        exit::FAILED,
        exit::RUNNING,
    ]
    .into_iter()
    .find(|c| codes.contains(c))
    .unwrap_or(exit::PASSED)
}

fn drive(
    store: &Store,
    root: &Path,
    cfg: &Config,
    batch: &BatchRow,
    max_wait: Option<&str>,
    json: bool,
) -> Result<u8> {
    let mode = mode_of(&batch.mode);
    let opts = Options::from_json(&batch.options);
    let budget = wait_budget(mode, max_wait)?;
    let started = Instant::now();
    let exe = std::env::current_exe()?;
    let n = batch.suites.len();
    if !json {
        eprintln!(
            "batch {}: {n} suites, waiting up to {} for {}",
            batch.id,
            format_duration(budget),
            until_name(mode)
        );
    }
    let mut results: Vec<Row> = Vec::new();
    // The suite that ended the wait, and what it showed.
    let mut stopper: Option<usize> = None;
    for (i, (suite, run)) in batch.suites.iter().enumerate() {
        if stopper.is_some() {
            // The wait ended: an earlier invocation's runs are still shown,
            // the rest are not run.
            let s = run.as_deref().map(|id| peek(store, id)).transpose()?;
            results.push((suite.clone(), run.clone(), s));
            continue;
        }
        let left = budget.saturating_sub(started.elapsed());
        let mut run = run.clone();
        let mut child = None;
        if run.is_none() {
            if left.is_zero() {
                // Out of budget between two suites: this one is not run.
                stopper = Some(results.len());
                results.push((suite.clone(), None, None));
                continue;
            }
            // Whoever claims the suite starts it; a second waiter finds the
            // first one's run and waits for that.
            let req = request(cfg, root, suite, &opts)?;
            match engine::create_batch_run(store, &req, &batch.id, i)? {
                Some(id) => {
                    child = Some(engine::spawn_supervisor(store, &exe, &id)?);
                    if !json {
                        eprintln!("suite {suite}: run {id} started");
                    }
                    run = Some(id);
                }
                None => run = store.batch(&batch.id)?.suites[i].1.clone(),
            }
        }
        let id = run.ok_or_else(|| anyhow!("batch {} lost the suite {suite}", batch.id))?;
        if child.is_none() {
            let s = peek(store, &id)?;
            if s.status.is_terminal() {
                // Ended before this invocation. A failure still ends a
                // `first-failure` batch; under `done`, a suite that stalled
                // or errored earlier is not a reason to stop again, or a
                // cancelled suite could never be got past.
                if matches!(mode, UntilArg::FirstFailure) && exit_code(&s) != exit::PASSED {
                    stopper = Some(results.len());
                }
                results.push((suite.clone(), Some(id), Some(s)));
                continue;
            }
        }
        // A suite already running was reported before: wait for what is new.
        let after = if child.is_none() {
            store.last_seq(&id)?
        } else {
            0
        };
        let s = wait_until(store, &id, mode, after, left, false)?;
        if s.reason == WaitReason::Done
            && let Some(c) = child.as_mut()
        {
            let _ = c.wait();
        }
        let code = exit_code(&s);
        let stop = match s.reason {
            WaitReason::Done => match mode {
                UntilArg::FirstFailure => code != exit::PASSED,
                // `done` goes on past a failed suite; a stall (a kill) or an
                // errored suite ends the wait.
                _ => code == exit::INFRA || code == exit::STALLED_OR_KILLED,
            },
            // Still running, failing, slow or stalled: the suite goes on,
            // detached, and the wait ends here.
            _ => true,
        };
        if stop {
            stopper = Some(results.len());
        }
        results.push((suite.clone(), Some(id), Some(s)));
    }
    // A stop between two suites points at the one before it.
    let codes: Vec<u8> = results
        .iter()
        .map(|(_, _, s)| s.as_ref().map_or(exit::RUNNING, exit_code))
        .collect();
    let code = worst(codes);
    if json {
        print_json(batch, &results, code);
        return Ok(code);
    }
    print_batch(&batch.id, mode, &results, stopper, code);
    Ok(code)
}

type Row = (String, Option<String>, Option<Summary>);

fn counts_text(s: &Summary) -> String {
    let c = &s.counts;
    if c.results() > 0 {
        format!(
            "  {} passed, {} failed",
            c.passed,
            c.failed + c.errored + c.subtests_failed
        )
    } else {
        String::new()
    }
}

/// One line for a suite: verdict, suite, run, time, counts.
pub fn suite_line(suite: &str, s: &Summary) -> String {
    let mut l = format!(
        "{}  suite {suite}  run {}  {}",
        render::verdict(s),
        s.run,
        format_duration(Duration::from_millis(s.elapsed_ms))
    );
    if let Some(c) = s.exit_code {
        l.push_str(&format!("  exit {c}"));
    }
    l.push_str(&counts_text(s));
    if !s.status.is_terminal() {
        l.push_str("  (still running; it goes on, detached)");
    }
    l
}

fn print_batch(id: &str, mode: UntilArg, rows: &[Row], stopper: Option<usize>, code: u8) {
    let n = rows.len();
    let ran: Vec<&Summary> = rows.iter().filter_map(|(_, _, s)| s.as_ref()).collect();
    // A suite that has not ended did not fail, and a pass that needs reading
    // (no test seen, a warning) is still a pass: the headline says which is which.
    let ended: Vec<&&Summary> = ran.iter().filter(|s| s.status.is_terminal()).collect();
    let bad = ended
        .iter()
        .filter(|s| s.outcome != Some(Outcome::Passed))
        .count();
    let unverified = ended
        .iter()
        .filter(|s| s.outcome == Some(Outcome::Passed) && !clean_pass(s))
        .count();
    let clean = ended.len() - bad - unverified;
    let running = ran.iter().filter(|s| !s.status.is_terminal()).count();
    let waiting = ran
        .iter()
        .filter(|s| !s.status.is_terminal() && s.waiting.is_some())
        .count();
    let not_run: Vec<&str> = rows
        .iter()
        .filter(|(_, _, s)| s.is_none())
        .map(|(n, _, _)| n.as_str())
        .collect();
    let verdict = match code {
        // A pass that needs reading is said in the headline, as a lone
        // run's is (RC1 of 0.4.0).
        exit::PASSED if unverified > 0 => "PASSED (unverified)".to_owned(),
        exit::PASSED => "PASSED".to_owned(),
        exit::RUNNING if ran.iter().all(|s| s.status.is_terminal()) => "RUNNING".to_owned(),
        // The headline of the suite that decided the exit code.
        c => ran
            .iter()
            .find(|s| exit_code(s) == c)
            .map(|s| render::verdict(s))
            .unwrap_or_else(|| "RUNNING".to_owned()),
    };
    let mut parts = Vec::new();
    if bad > 0 {
        parts.push(format!("{bad} of {n} suites did not pass"));
    }
    // Said beside something that did not finish or fail, so the reader can
    // tell the suites that are fine from the ones that are not.
    if clean > 0 && (bad > 0 || unverified > 0 || running > 0) {
        parts.push(format!("{clean} passed"));
    }
    if unverified > 0 {
        parts.push(format!("{unverified} passed unverified"));
    }
    if running > 0 {
        parts.push(if waiting == running {
            format!("{running} still running (waiting on a lock)")
        } else if waiting > 0 {
            format!("{running} still running ({waiting} waiting on a lock)")
        } else {
            format!("{running} still running")
        });
    }
    if !not_run.is_empty() {
        parts.push(format!("{} not run", not_run.len()));
    }
    if parts.is_empty() {
        println!("{verdict}  batch {id}  {n} suites passed");
    } else {
        println!("{verdict}  batch {id}  {}", parts.join(", "));
    }
    for (suite, _, s) in rows {
        if let Some(s) = s {
            println!("{}", suite_line(suite, s));
        }
    }
    if !not_run.is_empty() {
        println!("not run: {}", not_run.join(", "));
    }
    // The full block only for what did not pass.
    for s in ran.iter().filter(|s| !clean_pass(s)) {
        render::print_block(s, None, false);
    }
    let first_bad = ran.iter().find(|s| !clean_pass(s));
    let stopped_on = stopper
        .and_then(|i| rows.get(i))
        .and_then(|(_, _, s)| s.as_ref());
    // One command goes on while suites are left (ADR 0040 section 3); a
    // `first-failure` batch that ended on a failed suite has nothing to go
    // on with until it is fixed.
    let left = !not_run.is_empty() || running > 0;
    let next = match stopped_on {
        Some(s)
            if left
                && s.status.is_terminal()
                && matches!(mode, UntilArg::FirstFailure)
                && !clean_pass(s) =>
        {
            render::next_of(s, None)
        }
        _ if left => format!("prova wait {id}"),
        _ => first_bad.map_or_else(|| "done".to_owned(), |s| render::next_of(s, None)),
    };
    println!("next: {next}");
}

#[cfg(test)]
mod tests {
    use super::worst;

    /// ADR 0040 section 3: 4, then 3, then 1, then 5, then 0.
    #[test]
    fn the_worst_exit_is_ordered_most_severe_first() {
        assert_eq!(worst([0, 0]), 0);
        assert_eq!(worst([0, 5]), 5);
        assert_eq!(worst([5, 1]), 1);
        assert_eq!(worst([1, 3, 5]), 3);
        assert_eq!(worst([3, 4, 1]), 4);
        assert_eq!(worst([]), 0);
    }
}
