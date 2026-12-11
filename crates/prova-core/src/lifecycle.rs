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
    verdict: Option<Outcome>,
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

/// The run's verdict (ADR 0041, `decide` in `spec/run.qnt`): the exit code
/// is the verdict. A finished run is `Passed` on exit 0, `Errored` when the
/// command could not run (126, 127), and `Failed` on any other exit or a
/// signal prova did not send. A run prova ended (cancel, kill, stall
/// kill, lock wait) is `Errored`. Test outcomes, output and result files are
/// no argument: they are detail, and notes in the run's block.
pub fn decide(status: Status, exit_code: Option<i32>) -> Outcome {
    if status != Status::Finished {
        return Outcome::Errored;
    }
    match exit_code {
        Some(0) => Outcome::Passed,
        Some(126 | 127) => Outcome::Errored,
        // Any other exit, and a signal prova did not send.
        Some(_) | None => Outcome::Failed,
    }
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
            verdict: None,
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
        self.verdict = Some(decide(status, self.exit_code));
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

    /// ADR 0041, `outcomeFollowsExit`: exit code x test evidence. The verdict
    /// is a function of the exit code; no test outcome, open test or other
    /// evidence changes it. Table-driven over every combination.
    #[test]
    fn the_verdict_follows_the_exit_code_whatever_the_tests_did() {
        type Evidence<'a> = (&'a str, &'a [(&'a str, Outcome)], bool);
        let evidence: [Evidence; 5] = [
            ("no test", &[], false),
            ("all passed", &[("a", Outcome::Passed)], false),
            ("one failed", &[("a", Outcome::Failed)], false),
            ("one errored", &[("a", Outcome::Errored)], false),
            ("one never finished", &[("a", Outcome::Passed)], true),
        ];
        let exits: [(Option<i32>, Outcome); 9] = [
            (Some(0), Outcome::Passed),
            (Some(1), Outcome::Failed),
            (Some(2), Outcome::Failed),
            (Some(101), Outcome::Failed),
            (Some(125), Outcome::Failed),
            (Some(126), Outcome::Errored),
            (Some(127), Outcome::Errored),
            (Some(130), Outcome::Failed),
            (None, Outcome::Failed), // a signal prova did not send
        ];
        for (name, tests, unfinished) in evidence {
            for (exit, want) in exits {
                let mut l = Lifecycle::new();
                l.start().unwrap();
                for (t, o) in tests {
                    l.test_finished(t, *o).unwrap();
                }
                if unfinished {
                    l.test_started("hung").unwrap();
                }
                l.exited(exit).unwrap();
                l.end(Status::Finished).unwrap();
                assert_eq!(l.verdict(), Some(want), "{name}, exit {exit:?}");
            }
            // prova's own endings are errors whatever the exit code was.
            for ended in [Status::Cancelled, Status::Aborted] {
                let mut l = Lifecycle::new();
                l.start().unwrap();
                for (t, o) in tests {
                    l.test_finished(t, *o).unwrap();
                }
                l.exited(Some(0)).unwrap();
                l.end(ended).unwrap();
                assert_eq!(l.verdict(), Some(Outcome::Errored), "{name}, {ended:?}");
            }
        }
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
