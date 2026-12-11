//! Run lifecycle state machine. Mirrors `spec/run.qnt` action by action;
//! `tests/spec_replay.rs` checks the two agree on generated traces.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Outcome, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LifecycleError {
    #[error("run is {0:?}; this action needs another state")]
    WrongState(Status),
    #[error("run already ended; late event dropped")]
    RunTerminal,
    #[error("test already started or finished")]
    DuplicateTest,
    #[error("test was not started")]
    NotStarted,
    #[error("end status must be terminal")]
    NotTerminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lifecycle {
    status: Status,
    open: BTreeSet<String>,
    outcomes: BTreeMap<String, Outcome>,
    dropped: u64,
    /// Exit code of the process; `None` until it exits, or when a signal
    /// ended it.
    exit_code: Option<i32>,
    /// The framework's own report contradicts a pass (ADR 0017).
    contradiction: bool,
    verdict: Option<Outcome>,
    /// The suite declared a `pass` pattern (ADR 0040 section 5).
    pass_declared: bool,
    /// A line of the output matched the declared `pass` pattern.
    pass_seen: bool,
    /// A line of the output matched the declared `fail` pattern.
    fail_seen: bool,
    /// Names re-keyed under another test's (spec/run.qnt `superseded`):
    /// they never start or finish again.
    superseded: BTreeSet<String>,
    /// Stall and kill clocks, and the lock wait (ADR 0040 section 2).
    clocks: Clocks,
}

/// The run's clocks (spec/run.qnt `tick`, `lockBlocked`, `lockReleased`,
/// `lockWaitExceeded`), in whatever unit the caller ticks: milliseconds in
/// the supervisor, one tick in the spec.
///
/// A run blocked on a file lock held by a process that is not its own is
/// waiting: its `idle` (stall) clock and its `active` (kill) clock stand
/// still, and the time goes to `waited`, which has its own ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    stall: u64,
    kill: u64,
    ceiling: u64,
    idle: u64,
    active: u64,
    waited: u64,
    waiting: bool,
    lock_killed: bool,
}

impl Clocks {
    pub fn new(stall: u64, kill: u64, ceiling: u64) -> Clocks {
        Clocks {
            stall,
            kill,
            ceiling,
            idle: 0,
            active: 0,
            waited: 0,
            waiting: false,
            lock_killed: false,
        }
    }

    /// Time passes: to the wait while the run waits, else to both clocks.
    pub fn tick(&mut self, dt: u64) {
        if self.waiting {
            self.waited += dt;
        } else {
            self.idle += dt;
            self.active += dt;
        }
    }

    /// Something happened (output, CPU, a new process): the stall clock restarts.
    pub fn activity(&mut self) {
        self.idle = 0;
    }

    /// A process of the run is blocked on a lock whose holder is not one of
    /// the run's own: the run waits. Refused for a holder of its own (a
    /// deadlock: the run stalls) and past the kill limit.
    pub fn block(&mut self, foreign: bool) -> bool {
        if self.waiting || !foreign || self.active >= self.kill {
            return false;
        }
        self.waiting = true;
        self.idle = 0;
        true
    }

    /// The lock was released: the clocks go on, the stall clock from zero.
    pub fn release(&mut self) -> bool {
        if !self.waiting {
            return false;
        }
        self.waiting = false;
        self.idle = 0;
        true
    }

    pub fn waiting(&self) -> bool {
        self.waiting
    }
    pub fn idle(&self) -> u64 {
        self.idle
    }
    pub fn active(&self) -> u64 {
        self.active
    }
    pub fn waited(&self) -> u64 {
        self.waited
    }
    /// The run is stalled: idle for the stall budget, and not waiting.
    pub fn stalled(&self) -> bool {
        !self.waiting && self.idle >= self.stall
    }
    /// `kill_after` ran out on the time the run was not waiting.
    pub fn kill_due(&self) -> bool {
        self.active >= self.kill
    }
    /// The lock wait ran out its ceiling (`lock_wait_max`).
    pub fn ceiling_due(&self) -> bool {
        self.waiting && self.waited >= self.ceiling
    }
    /// The run ended by running out the lock-wait ceiling.
    pub fn lock_killed(&self) -> bool {
        self.lock_killed
    }
}

/// What the suite's declared patterns saw (ADR 0040 section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Declared {
    /// A `pass` pattern was declared.
    pub pass_declared: bool,
    /// A line matched the `pass` pattern.
    pub pass_seen: bool,
    /// A line matched the `fail` pattern.
    pub fail_seen: bool,
}

/// The run's verdict (ADR 0017, `decide` in `spec/run.qnt`): a pass must be
/// earned. `Passed`, `Failed` (a test failed, or the evidence contradicts a
/// pass, or a non-zero exit) or `Errored` (the run did not finish normally,
/// the command could not start, or a signal ended it). A `fail` match fails
/// the run and wins over a `pass` match; a declared `pass` never matched
/// fails an exit 0; a `pass` match never excuses a failure (ADR 0040 §5).
pub fn decide(
    status: Status,
    exit_code: Option<i32>,
    outcomes: &BTreeMap<String, Outcome>,
    contradiction: bool,
    declared: Declared,
) -> Outcome {
    if status != Status::Finished {
        return Outcome::Errored;
    }
    match exit_code {
        Some(126 | 127) | None => return Outcome::Errored,
        _ => {}
    }
    if outcomes
        .values()
        .any(|o| matches!(o, Outcome::Failed | Outcome::Errored))
        || contradiction
        || declared.fail_seen
    {
        return Outcome::Failed;
    }
    if exit_code != Some(0) || (declared.pass_declared && !declared.pass_seen) {
        return Outcome::Failed;
    }
    Outcome::Passed
}

impl Default for Lifecycle {
    fn default() -> Self {
        Lifecycle::new()
    }
}

impl Lifecycle {
    pub fn new() -> Lifecycle {
        Lifecycle {
            status: Status::Created,
            open: BTreeSet::new(),
            outcomes: BTreeMap::new(),
            dropped: 0,
            exit_code: None,
            contradiction: false,
            verdict: None,
            pass_declared: false,
            pass_seen: false,
            fail_seen: false,
            superseded: BTreeSet::new(),
            clocks: Clocks::new(u64::MAX, u64::MAX, u64::MAX),
        }
    }

    /// The clock limits: stall, kill, lock-wait ceiling, in the unit of `tick`.
    pub fn set_limits(&mut self, stall: u64, kill: u64, ceiling: u64) {
        self.clocks = Clocks::new(stall, kill, ceiling);
    }

    pub fn clocks(&self) -> &Clocks {
        &self.clocks
    }

    /// Time passes while the run runs (`tick`). The spec bounds the clocks:
    /// no tick past the kill limit, or past the ceiling while waiting.
    pub fn tick(&mut self, dt: u64) -> Result<(), LifecycleError> {
        if self.status != Status::Running {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.clocks.tick(dt);
        Ok(())
    }

    /// A process of the run blocks on a lock (`lockBlocked`).
    pub fn lock_blocked(&mut self, foreign: bool) -> Result<(), LifecycleError> {
        if self.status != Status::Running || !self.clocks.block(foreign) {
            return Err(LifecycleError::WrongState(self.status));
        }
        Ok(())
    }

    /// The lock was released (`lockReleased`).
    pub fn lock_released(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Running || !self.clocks.release() {
            return Err(LifecycleError::WrongState(self.status));
        }
        Ok(())
    }

    /// The wait ran out its ceiling: the run is to be killed, and may then
    /// end only aborted, so errored. The supervisor marks it here and ends the
    /// run once the processes are gone.
    pub fn lock_wait_ceiling(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Running || !self.clocks.ceiling_due() {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.clocks.lock_killed = true;
        Ok(())
    }

    /// The ceiling and the end in one step (`lockWaitExceeded`).
    pub fn lock_wait_exceeded(&mut self) -> Result<Vec<String>, LifecycleError> {
        self.lock_wait_ceiling()?;
        self.end(Status::Aborted)
    }

    /// Rebuild from a stored status, for processes that only need to guard
    /// the next transition (open tests are not needed for that).
    pub fn at(status: Status) -> Lifecycle {
        Lifecycle {
            status,
            ..Lifecycle::new()
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
    pub fn open(&self) -> &BTreeSet<String> {
        &self.open
    }
    pub fn outcomes(&self) -> &BTreeMap<String, Outcome> {
        &self.outcomes
    }
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }
    pub fn contradicted(&self) -> bool {
        self.contradiction
    }
    /// The verdict, once the run ended.
    pub fn verdict(&self) -> Option<Outcome> {
        self.verdict
    }

    /// The process exited (`None`: a signal ended it).
    pub fn exited(&mut self, code: Option<i32>) -> Result<(), LifecycleError> {
        if self.status != Status::Running {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.exit_code = code;
        Ok(())
    }

    /// The framework's own report contradicts a pass.
    pub fn contradict(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Running {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.contradiction = true;
        Ok(())
    }

    /// The suite declared a `pass` pattern: an input, fixed before the run
    /// starts (spec/run.qnt `declarePass`).
    pub fn declare_pass(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Created {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.pass_declared = true;
        Ok(())
    }

    /// A line matched the declared `pass` pattern (`passMatched`).
    pub fn pass_matched(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Running || !self.pass_declared {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.pass_seen = true;
        Ok(())
    }

    /// A line matched the declared `fail` pattern (`failMatched`).
    pub fn fail_matched(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Running {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.fail_seen = true;
        Ok(())
    }

    /// What the declared patterns saw.
    pub fn declared(&self) -> Declared {
        Declared {
            pass_declared: self.pass_declared,
            pass_seen: self.pass_seen,
            fail_seen: self.fail_seen,
        }
    }

    pub fn start(&mut self) -> Result<(), LifecycleError> {
        if self.status != Status::Created {
            return Err(LifecycleError::WrongState(self.status));
        }
        self.status = Status::Running;
        Ok(())
    }

    fn reject_late(&mut self) -> Result<(), LifecycleError> {
        if self.status.is_terminal() {
            self.dropped += 1;
            return Err(LifecycleError::RunTerminal);
        }
        if self.status != Status::Running {
            return Err(LifecycleError::WrongState(self.status));
        }
        Ok(())
    }

    /// Starts a test once, or again after a failed attempt: a retry
    /// (spec/run.qnt, ADR 0024).
    pub fn test_started(&mut self, test: &str) -> Result<(), LifecycleError> {
        self.reject_late()?;
        if self.open.contains(test)
            || self.superseded.contains(test)
            || self.outcomes.get(test).is_some_and(|o| !o.is_failure())
        {
            return Err(LifecycleError::DuplicateTest);
        }
        self.open.insert(test.to_owned());
        Ok(())
    }

    /// Records an outcome. Frameworks that report only results (no start
    /// event) are accepted: the start is implied.
    /// A retry's start may be implied too: after a failed attempt.
    pub fn test_finished(&mut self, test: &str, outcome: Outcome) -> Result<(), LifecycleError> {
        self.reject_late()?;
        if self.superseded.contains(test)
            || (!self.open.remove(test) && self.outcomes.get(test).is_some_and(|o| !o.is_failure()))
        {
            return Err(LifecycleError::DuplicateTest);
        }
        self.outcomes.insert(test.to_owned(), outcome);
        Ok(())
    }

    /// A test that already has a result is executed again and fails (Go's
    /// `-count=N`): the failure is recorded, never hidden behind an earlier
    /// pass (spec/run.qnt `testRepeated`). Anything else is refused.
    pub fn test_repeated(&mut self, test: &str, outcome: Outcome) -> Result<(), LifecycleError> {
        self.reject_late()?;
        if self.open.contains(test) || !self.outcomes.contains_key(test) || !outcome.is_failure() {
            return Err(LifecycleError::DuplicateTest);
        }
        self.outcomes.insert(test.to_owned(), outcome);
        Ok(())
    }

    /// A result recorded under a provisional name is re-keyed: its test is
    /// `by`, whose own result is already recorded. The provisional entry
    /// leaves the outcomes (spec/run.qnt `superseded`).
    pub fn supersede(&mut self, test: &str, by: &str) -> Result<(), LifecycleError> {
        self.reject_late()?;
        if test == by
            || self.open.contains(test)
            || !self.outcomes.contains_key(test)
            || !self.outcomes.contains_key(by)
        {
            return Err(LifecycleError::DuplicateTest);
        }
        self.outcomes.remove(test);
        self.superseded.insert(test.to_owned());
        Ok(())
    }

    /// Ends the run; open tests become errored.
    pub fn end(&mut self, status: Status) -> Result<Vec<String>, LifecycleError> {
        if !status.is_terminal() {
            return Err(LifecycleError::NotTerminal);
        }
        match self.status {
            Status::Running => {}
            Status::Created if status == Status::Cancelled => {}
            s if s.is_terminal() => return Err(LifecycleError::RunTerminal),
            s => return Err(LifecycleError::WrongState(s)),
        }
        // A run that ran out its lock-wait ceiling ends aborted, never
        // finished (`ceilingIsAnError`).
        if self.clocks.lock_killed && status != Status::Aborted {
            return Err(LifecycleError::WrongState(self.status));
        }
        // Nothing is waited for once the run ended.
        self.clocks.waiting = false;
        let closed: Vec<String> = std::mem::take(&mut self.open).into_iter().collect();
        for t in &closed {
            self.outcomes.insert(t.clone(), Outcome::Errored);
        }
        self.status = status;
        self.verdict = Some(decide(
            status,
            self.exit_code,
            &self.outcomes,
            self.contradiction,
            self.declared(),
        ));
        Ok(closed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go's `-count=3`: pass, fail, pass of one test. The failure after the
    /// pass is recorded; a repeated pass is not an event.
    #[test]
    fn a_failure_after_a_pass_is_recorded_as_a_repeat() {
        let mut l = Lifecycle::new();
        l.start().unwrap();
        l.test_started("a").unwrap();
        l.test_finished("a", Outcome::Passed).unwrap();
        assert!(l.test_repeated("a", Outcome::Passed).is_err());
        l.test_repeated("a", Outcome::Failed).unwrap();
        assert_eq!(l.outcomes()["a"], Outcome::Failed);
        // A test never seen cannot be a repeat.
        assert!(l.test_repeated("b", Outcome::Failed).is_err());
        l.test_finished("a", Outcome::Passed).unwrap(); // the third execution
        l.exited(Some(1)).unwrap();
        l.end(Status::Finished).unwrap();
        assert_eq!(l.verdict(), Some(Outcome::Failed));
    }

    #[test]
    fn a_pass_must_be_earned() {
        let run = |exit: Option<i32>, tests: &[(&str, Outcome)], unfinished: bool, contra: bool| {
            let mut l = Lifecycle::new();
            l.start().unwrap();
            for (t, o) in tests {
                l.test_finished(t, *o).unwrap();
            }
            if unfinished {
                l.test_started("hung").unwrap();
            }
            if contra {
                l.contradict().unwrap();
            }
            l.exited(exit).unwrap();
            l.end(Status::Finished).unwrap();
            l.verdict().unwrap()
        };
        let ok = [("a", Outcome::Passed)];
        assert_eq!(run(Some(0), &ok, false, false), Outcome::Passed);
        assert_eq!(
            run(Some(0), &ok, true, false),
            Outcome::Failed,
            "unfinished test"
        );
        assert_eq!(
            run(Some(0), &ok, false, true),
            Outcome::Failed,
            "framework says otherwise"
        );
        assert_eq!(
            run(Some(0), &[("a", Outcome::Errored)], false, false),
            Outcome::Failed
        );
        assert_eq!(
            run(Some(127), &[], false, false),
            Outcome::Errored,
            "could not start"
        );
        assert_eq!(run(None, &ok, false, false), Outcome::Errored, "signal");
        assert_eq!(run(Some(1), &ok, false, false), Outcome::Failed);
    }

    /// ADR 0040 section 5: declared patterns, as in `spec/run.qnt`.
    #[test]
    fn declared_patterns_decide_an_exit_zero() {
        let run = |declare: bool, pass: bool, fail: bool, exit: i32, failed_test: bool| {
            let mut l = Lifecycle::new();
            if declare {
                l.declare_pass().unwrap();
            }
            l.start().unwrap();
            if pass {
                l.pass_matched().unwrap();
            }
            if fail {
                l.fail_matched().unwrap();
            }
            if failed_test {
                l.test_finished("a", Outcome::Failed).unwrap();
            }
            l.exited(Some(exit)).unwrap();
            l.end(Status::Finished).unwrap();
            l.verdict().unwrap()
        };
        assert_eq!(run(true, true, false, 0, false), Outcome::Passed);
        assert_eq!(
            run(true, false, false, 0, false),
            Outcome::Failed,
            "not seen"
        );
        assert_eq!(
            run(true, true, true, 0, false),
            Outcome::Failed,
            "fail wins"
        );
        assert_eq!(run(false, false, true, 0, false), Outcome::Failed);
        assert_eq!(run(true, true, false, 1, false), Outcome::Failed, "exit");
        assert_eq!(run(true, true, false, 0, true), Outcome::Failed, "test");
        assert_eq!(run(false, false, false, 0, false), Outcome::Passed);
        assert_eq!(run(true, true, false, 127, false), Outcome::Errored);
    }

    #[test]
    fn patterns_are_declared_before_the_start_and_matched_only_while_running() {
        let mut l = Lifecycle::new();
        assert!(l.pass_matched().is_err(), "nothing declared, not running");
        l.start().unwrap();
        assert!(l.declare_pass().is_err(), "an input, fixed at start");
        assert!(l.pass_matched().is_err(), "no pass pattern declared");
        l.end(Status::Finished).unwrap();
        assert!(l.fail_matched().is_err(), "the run ended");
    }

    #[test]
    fn late_result_after_cancel_is_rejected() {
        let mut l = Lifecycle::new();
        l.start().unwrap();
        l.test_started("a").unwrap();
        assert_eq!(l.end(Status::Cancelled).unwrap(), vec!["a".to_string()]);
        assert_eq!(
            l.test_finished("a", Outcome::Passed),
            Err(LifecycleError::RunTerminal)
        );
        assert_eq!(l.status(), Status::Cancelled);
        assert_eq!(l.outcomes().get("a"), Some(&Outcome::Errored));
        assert_eq!(l.dropped(), 1);
    }

    #[test]
    fn terminal_states_are_absorbing() {
        let mut l = Lifecycle::new();
        l.start().unwrap();
        l.end(Status::Finished).unwrap();
        assert_eq!(l.end(Status::Aborted), Err(LifecycleError::RunTerminal));
        assert_eq!(l.start(), Err(LifecycleError::WrongState(Status::Finished)));
        assert_eq!(l.status(), Status::Finished);
    }

    #[test]
    fn result_only_frameworks_imply_start() {
        let mut l = Lifecycle::new();
        l.start().unwrap();
        l.test_finished("x", Outcome::Passed).unwrap();
        assert_eq!(
            l.test_finished("x", Outcome::Failed),
            Err(LifecycleError::DuplicateTest)
        );
    }

    /// ADR 0024: a failed test may run again; its last attempt decides.
    #[test]
    fn a_retry_after_a_failure_replaces_it() {
        let mut l = Lifecycle::new();
        l.start().unwrap();
        l.test_finished("x", Outcome::Failed).unwrap();
        l.test_finished("x", Outcome::Passed).unwrap();
        l.exited(Some(0)).unwrap();
        l.end(Status::Finished).unwrap();
        assert_eq!(l.verdict(), Some(Outcome::Passed));
    }

    /// ADR 0040 section 2 (`ceilingIsAnError`): a run that ran out its lock
    /// wait may end only aborted, and aborted is errored.
    #[test]
    fn a_run_that_ran_out_its_lock_wait_ends_aborted_and_errored() {
        let mut l = Lifecycle::new();
        l.set_limits(2, 3, 3);
        l.start().unwrap();
        l.lock_blocked(true).unwrap();
        assert!(l.lock_wait_ceiling().is_err(), "not at the ceiling yet");
        for _ in 0..3 {
            l.tick(1).unwrap();
        }
        l.lock_wait_ceiling().unwrap();
        assert!(l.end(Status::Finished).is_err(), "never finished");
        l.end(Status::Aborted).unwrap();
        assert_eq!(l.verdict(), Some(Outcome::Errored));
        assert!(l.clocks().lock_killed() && !l.clocks().waiting());
    }

    #[test]
    fn cancel_before_start_is_allowed() {
        let mut l = Lifecycle::new();
        l.end(Status::Cancelled).unwrap();
        assert_eq!(l.status(), Status::Cancelled);
        let mut l = Lifecycle::new();
        assert_eq!(
            l.end(Status::Finished),
            Err(LifecycleError::WrongState(Status::Created))
        );
    }
}
