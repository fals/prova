// Run lifecycle (ADR 0002, 0004, 0011).
//
// A run is created with immutable inputs, started, observes test events,
// and ends exactly once: finished, cancelled, or aborted. Events arriving
// after the end are rejected and counted, never recorded.
//
// Verdict (ADR 0017): a pass must be earned. The run's verdict is decided at
// the end from all the evidence: the exit code, every test outcome (an open
// test is closed as errored), and contradictions the framework itself
// reports (its summary counts more failures than were seen, it says no test
// ran, or the suite's tests disappeared).
module runLifecycle {
  type Status = Created | Running | Finished | Cancelled | Aborted
  type Outcome = Passed | Failed | Skipped | Errored
  type Verdict = Undecided | Pass | Fail | Error
  type Ev =
    | TestStarted(str)
    | TestFinished({ test: str, outcome: Outcome })
    | RunEnded(Status)
    | Superseded(str)

  // Bounded model: two tests are enough to expose interleavings.
  pure val TESTS = Set("a", "b")

  var status: Status
  var log: List[Ev]
  var open: Set[str]
  var outcomes: str -> Outcome
  var inputs: int
  var frozenInputs: int
  var dropped: int
  var exitCode: int
  var contradiction: bool
  var verdict: Verdict
  // ADR 0040 section 5: the suite declared a `pass` pattern; a line matched
  // it, or a `fail` pattern, while the run went on.
  var passDeclared: bool
  var passSeen: bool
  var failSeen: bool
  // ADR 0040 section 2: a run blocked on a file lock held by a process that
  // is not its own is waiting, not stalled. While it waits its stall clock
  // (`idle`) and its kill clock (`active`) are paused, and the wait is
  // bounded by its own ceiling (`waited`, in the same ticks as the clocks).
  var waiting: bool
  var idle: int
  var active: int
  var waited: int
  var lockKilled: bool

  // Exit codes the process can end with, in the bounded model: success,
  // failure, could not start (command not found).
  pure val EXITS = Set(0, 1, 127)

  // Clock limits in ticks: stall_after, kill_after, lock_wait_max.
  pure val STALL = 2
  pure val KILL = 3
  pure val CEILING = 3

  // A declared `fail` match fails the run and wins over a `pass` match; a
  // declared `pass` that was never matched fails an exit 0 (ADR 0040 section
  // 5). A pass match is evidence, never a way out of a failure.
  pure def decide(
    s: Status, code: int, out: str -> Outcome, contra: bool,
    passDecl: bool, passMatch: bool, failMatch: bool
  ): Verdict =
    if (s != Finished) Error
    else if (code == 126 or code == 127) Error
    else if (out.keys().exists(t => out.get(t) == Failed or out.get(t) == Errored)) Fail
    else if (contra) Fail
    else if (failMatch) Fail
    else if (code != 0) Fail
    else if (passDecl and not(passMatch)) Fail
    else Pass

  // Quarantine (ADR 0027, 0034): it labels tests and never changes the
  // verdict, so it has no part here: a failing quarantined test fails the
  // run like any other (`passIsEarned` holds for it too).

  pure def isTerminal(s: Status): bool =
    s == Finished or s == Cancelled or s == Aborted

  action init = all {
    status' = Created,
    log' = List(),
    open' = Set(),
    outcomes' = Map(),
    inputs' = 0,
    frozenInputs' = 0,
    dropped' = 0,
    exitCode' = 0,
    contradiction' = false,
    verdict' = Undecided,
    passDeclared' = false,
    passSeen' = false,
    failSeen' = false,
    waiting' = false,
    idle' = 0,
    active' = 0,
    waited' = 0,
    lockKilled' = false,
  }

  // Inputs may change only while the run is still being created.
  action setInputs(v: int): bool = all {
    status == Created,
    inputs' = v,
    frozenInputs' = frozenInputs,
    status' = status, log' = log, open' = open, outcomes' = outcomes, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  action start = all {
    status == Created,
    status' = Running,
    frozenInputs' = inputs,
    log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // The suite's declared patterns are part of its inputs: fixed before start.
  action declarePass = all {
    status == Created,
    not(passDeclared),
    passDeclared' = true,
    passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
  }

  // A line of the run's output matched the declared `pass` pattern. Only
  // while the run goes on, and only when a pattern was declared.
  action passMatched = all {
    status == Running,
    passDeclared,
    passSeen' = true,
    passDeclared' = passDeclared, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
  }

  // A line matched the declared `fail` pattern (whether `pass` is declared
  // or not: the engine only reports it for a suite that declared one).
  action failMatched = all {
    status == Running,
    failSeen' = true,
    waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
    passDeclared' = passDeclared, passSeen' = passSeen,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
  }

  pure def isFailure(o: Outcome): bool = o == Failed or o == Errored

  // A test starts once, or again after it failed: a retry (ADR 0024). The
  // retry's outcome replaces the failed one; whether a pass on retry is
  // trusted is decided outside the lifecycle (it is flagged, not green).
  action testStarted(t: str): bool = all {
    status == Running,
    not(open.contains(t)),
    not(outcomes.keys().contains(t)) or isFailure(outcomes.get(t)),
    // A superseded name is gone: its test is the one that replaced it.
    not(log.indices().exists(i => log[i] == Superseded(t))),
    log' = log.append(TestStarted(t)),
    open' = open.union(Set(t)),
    status' = status, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  action testFinished(t: str, o: Outcome): bool = all {
    status == Running,
    open.contains(t),
    log' = log.append(TestFinished({ test: t, outcome: o })),
    open' = open.exclude(Set(t)),
    outcomes' = outcomes.put(t, o),
    status' = status,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // A test that already has a result is executed again and fails (Go's
  // `-count=N` repeats executions, it does not retry them). The failure is
  // recorded: it must never hide behind an earlier pass. A repeated pass
  // changes nothing and is not an event.
  action testRepeated(t: str, o: Outcome): bool = all {
    status == Running,
    not(open.contains(t)),
    outcomes.keys().contains(t),
    isFailure(o),
    log' = log.append(TestFinished({ test: t, outcome: o })),
    outcomes' = outcomes.put(t, o),
    open' = open, status' = status,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // A result recorded under a provisional name is re-keyed: its test is
  // `by`, whose own result is already recorded (a Go test once its package
  // is known, a console name once the report names it). The provisional
  // entry leaves the outcomes: one test, one result (round 15: its failure
  // stayed in the verdict after a rerun passed).
  action superseded(t: str, by: str): bool = all {
    status == Running,
    t != by,
    not(open.contains(t)),
    outcomes.keys().contains(t),
    outcomes.keys().contains(by),
    outcomes' = outcomes.keys().exclude(Set(t)).mapBy(k => outcomes.get(k)),
    log' = log.append(Superseded(t)), open' = open, status' = status,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // The process exits (before the run is recorded as ended).
  action exited(code: int): bool = all {
    status == Running,
    exitCode' = code,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // The framework's own report contradicts a pass.
  action contradicted = all {
    status == Running,
    contradiction' = true,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // Ending closes every open test as errored, then records the end.
  action endRun(s: Status, byLock: bool): bool = all {
    status == Running,
    isTerminal(s),
    val closing = open.fold(outcomes, (m, t) => m.put(t, Errored))
    all {
      outcomes' = closing,
      open' = Set(),
      log' = log.append(RunEnded(s)),
      status' = s,
      inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
      exitCode' = exitCode, contradiction' = contradiction,
      passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen,
      // The run ended: nothing is waited for any more.
      waiting' = false, idle' = idle, active' = active, waited' = waited,
      lockKilled' = byLock,
      verdict' = decide(s, exitCode, closing, contradiction, passDeclared, passSeen, failSeen),
    },
  }

  action end(s: Status): bool = endRun(s, false)

  // ADR 0040 section 2: the clocks. One tick is one unit of time. A run
  // that waits on a lock held by a process outside its own tree spends the
  // tick on `waited`: its stall clock (`idle`) and its kill clock (`active`)
  // stand still. Otherwise both advance.
  action tick = all {
    status == Running,
    if (waiting) all {
      waited < CEILING,
      waited' = waited + 1, idle' = idle, active' = active,
    } else all {
      active < KILL,
      idle' = idle + 1, active' = active + 1, waited' = waited,
    },
    waiting' = waiting, lockKilled' = lockKilled,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
    passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen,
  }

  // A process of the run blocks on a lock. `foreign`: its holder is not one
  // of the run's own processes (or is unknown). A holder inside the run's
  // own tree does not make the run wait: it is a deadlock, and it stalls.
  action lockBlocked(foreign: bool): bool = all {
    status == Running,
    not(waiting),
    foreign,
    // A run past its kill limit is being killed, not waiting.
    active < KILL,
    waiting' = true,
    idle' = 0,
    active' = active, waited' = waited, lockKilled' = lockKilled,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
    passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen,
  }

  // The lock was released (or the wait is no longer on a foreign holder).
  action lockReleased = all {
    status == Running,
    waiting,
    waiting' = false,
    idle' = 0,
    active' = active, waited' = waited, lockKilled' = lockKilled,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict,
    passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen,
  }

  // The lock wait ran out its ceiling (`lock_wait_max`): the run is killed
  // and ends errored, so every run stays bounded (ADR 0004).
  action lockWaitExceeded = all {
    waiting,
    waited >= CEILING,
    endRun(Aborted, true),
  }

  // Cancel before start is allowed too: nothing ran.
  action cancelCreated = all {
    status == Created,
    status' = Cancelled,
    frozenInputs' = inputs,
    log' = log.append(RunEnded(Cancelled)),
    open' = open, outcomes' = outcomes,
    inputs' = inputs, dropped' = dropped,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = Error, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  // A test event that arrives after the end: rejected, counted.
  action late(t: str, o: Outcome): bool = all {
    isTerminal(status),
    dropped' = dropped + 1,
    status' = status, log' = log, open' = open, outcomes' = outcomes,
    inputs' = inputs, frozenInputs' = frozenInputs,
    exitCode' = exitCode, contradiction' = contradiction, verdict' = verdict, passDeclared' = passDeclared, passSeen' = passSeen, failSeen' = failSeen, waiting' = waiting, idle' = idle, active' = active, waited' = waited, lockKilled' = lockKilled,
  }

  action step = {
    nondet t = TESTS.oneOf()
    nondet b = TESTS.oneOf()
    nondet o = Set(Passed, Failed, Skipped, Errored).oneOf()
    nondet s = Set(Finished, Cancelled, Aborted).oneOf()
    nondet v = 1.to(3).oneOf()
    nondet code = EXITS.oneOf()
    nondet foreign = Set(true, false).oneOf()
    any {
      exited(code),
      contradicted,
      declarePass,
      passMatched,
      failMatched,
      setInputs(v),
      start,
      testStarted(t),
      testFinished(t, o),
      testRepeated(t, o),
      superseded(t, b),
      tick,
      lockBlocked(foreign),
      lockReleased,
      lockWaitExceeded,
      end(s),
      cancelCreated,
      late(t, o),
    }
  }

  // ---------------- invariants

  // Nothing is recorded after the run ended.
  val nothingAfterEnd =
    log.indices().forall(i => match log[i] {
      | RunEnded(_) => i == log.length() - 1
      | _ => true
    })

  // The end is recorded exactly when the status is terminal.
  val endMatchesStatus =
    isTerminal(status) iff (log.length() > 0 and match log[log.length() - 1] {
      | RunEnded(s) => s == status
      | _ => false
    })

  // A terminal run has no open tests.
  val terminalHasNoOpenTests = isTerminal(status) implies open == Set()

  // Each test has at most one outcome, and only tests that started have one.
  val outcomesOnlyForStarted =
    outcomes.keys().forall(t => log.indices().exists(i => log[i] == TestStarted(t)))

  // A test starts again only after a failed attempt: the last result
  // recorded for it before each start is a failure.
  pure def finishedOf(e: Ev, t: str): bool = match e {
    | TestFinished(f) => f.test == t
    | _ => false
  }
  pure def failedEv(e: Ev): bool = match e {
    | TestFinished(f) => isFailure(f.outcome)
    | _ => false
  }
  val retriesFollowFailures =
    log.indices().forall(i => match log[i] {
      | TestStarted(t) => log.indices().forall(j =>
          (j < i and finishedOf(log[j], t)
            and not(log.indices().exists(k => k > j and k < i and finishedOf(log[k], t))))
          implies failedEv(log[j]))
      | _ => true
    })

  // Inputs never change after creation.
  val inputsFrozen = status != Created implies inputs == frozenInputs

  // A pass is earned: the process exited 0, no test failed or errored (an
  // unfinished test counts as errored), and nothing contradicts it.
  val passIsEarned =
    verdict == Pass implies all {
      status == Finished,
      exitCode == 0,
      outcomes.keys().forall(t => outcomes.get(t) != Failed and outcomes.get(t) != Errored),
      not(contradiction),
      // Declared patterns: the `pass` line was seen, no `fail` line was.
      passDeclared implies passSeen,
      not(failSeen),
    }

  // A command that could not start is not a test failure.
  val couldNotStartIsAnError =
    (status == Finished and (exitCode == 126 or exitCode == 127)) implies verdict == Error

  // The verdict exists exactly when the run ended.
  val verdictAtEnd = isTerminal(status) iff verdict != Undecided

  // A waiting run is a running one, and its stall clock does not run: it is
  // never called stalled while it waits (ADR 0040 section 2).
  val waitingOnlyWhileRunning = waiting implies status == Running
  val noStallWhileWaiting = waiting implies idle < STALL
  // Its kill clock does not run either: the time waited never counts
  // against kill_after.
  val killClockExcludesTheWait = waiting implies active < KILL
  // The wait is bounded by its own ceiling, and a run that ran it out is
  // errored, never passed.
  val lockWaitIsBounded = waited <= CEILING
  val ceilingIsAnError =
    lockKilled implies (status == Aborted and verdict == Error and waited >= CEILING)

  // A witness, not a safety property: `quint run --invariant lockWaitIsNeverExceeded`
  // stops at a run that ran out its lock-wait ceiling, and its trace is the
  // committed one that exercises `lockWaitExceeded` in the replay test.
  val lockWaitIsNeverExceeded = not(lockKilled)

  val safety = all {
    waitingOnlyWhileRunning,
    noStallWhileWaiting,
    killClockExcludesTheWait,
    lockWaitIsBounded,
    ceilingIsAnError,
    passIsEarned,
    couldNotStartIsAnError,
    verdictAtEnd,
    nothingAfterEnd,
    endMatchesStatus,
    terminalHasNoOpenTests,
    outcomesOnlyForStarted,
    inputsFrozen,
    retriesFollowFailures,
  }

  // Regression: the cancel-versus-late-result race from ADR 0011.
  run cancelRaceTest =
    init
      .then(start)
      .then(testStarted("a"))
      .then(end(Cancelled))
      .then(late("a", Passed))
      .then(all {
        assert(safety),
        assert(dropped == 1),
        assert(outcomes.get("a") == Errored),
        late("b", Failed),
      })

  // ADR 0017 case 8: a test that never finished fails the run, exit 0 or not.
  run unfinishedTestFailsTest =
    init.then(start).then(testStarted("a")).then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  // ADR 0017 case 9: the framework's summary beats its exit code.
  run contradictionFailsTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(contradicted).then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), late("a", Passed) })

  // ADR 0017 case 15: a command that could not start is an error.
  run notFoundIsAnErrorTest =
    init.then(start).then(exited(127)).then(end(Finished))
      .then(all { assert(verdict == Error), late("a", Passed) })

  // ADR 0024: a test that failed and then passed on a retry passes; the
  // run's verdict follows each test's last attempt.
  run retryPassTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Failed))
      .then(testStarted("a")).then(testFinished("a", Passed))
      .then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Pass), assert(safety), late("a", Passed) })

  // Go -count=3: pass, fail, pass of one test. The failure is recorded after
  // the pass, and the last execution is what the test ends as.
  run repeatedFailureTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(testRepeated("a", Failed))
      .then(all { assert(outcomes.get("a") == Failed), exited(1) })
      .then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  // A repeated pass is not an event.
  run repeatedPassIsNotAnEventTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(testRepeated("a", Passed)).fail()

  // A passed test does not start again.
  run noRestartAfterPassTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(testStarted("a")).fail()

  // ADR 0034: a run whose only failing test is quarantined still fails;
  // nothing a quarantine knows turns a failure into a pass.
  run quarantinedFailureStillFailsTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(testStarted("b")).then(testFinished("b", Failed))
      .then(exited(1)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  // Round 15: a provisional result re-keyed under its real name leaves the
  // outcomes; a failure of it no longer counts once the test passed.
  run supersededResultLeavesTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Failed))
      .then(testStarted("b")).then(testFinished("b", Failed))
      .then(testStarted("b")).then(testFinished("b", Passed))
      .then(superseded("a", "b"))
      .then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Pass), assert(safety), late("a", Passed) })

  // ADR 0040 section 5: a declared `pass` pattern that never matched fails
  // an exit 0; once it matches the run passes.
  run passPatternNotSeenFailsTest =
    init.then(declarePass).then(start).then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  run passPatternSeenPassesTest =
    init.then(declarePass).then(start).then(passMatched).then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Pass), assert(safety), late("a", Passed) })

  // A fail match wins over a pass match, and a pass match never excuses a
  // non-zero exit or a failed test.
  run failPatternWinsTest =
    init.then(declarePass).then(start).then(passMatched).then(failMatched)
      .then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  run passPatternNeverExcusesAFailureTest =
    init.then(declarePass).then(start).then(passMatched)
      .then(testStarted("a")).then(testFinished("a", Failed))
      .then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  run failMatchWithoutPassDeclaredFailsTest =
    init.then(start).then(failMatched).then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Fail), assert(safety), late("a", Passed) })

  // A pass pattern cannot be declared once the run started.
  run declareAfterStartIsRefusedTest =
    init.then(start).then(declarePass).fail()

  run cleanPassTest =
    init.then(start).then(testStarted("a")).then(testFinished("a", Passed))
      .then(exited(0)).then(end(Finished))
      .then(all { assert(verdict == Pass), late("a", Passed) })


  // ADR 0040 section 2: a run waiting on a foreign lock is not stalled, and
  // its kill clock stands still; once released the clocks go on.
  run lockWaitPausesTheClocksTest =
    init.then(start).then(tick).then(lockBlocked(true))
      .then(tick).then(tick)
      .then(all { assert(idle == 0 and waited == 2 and active == 1), assert(safety), lockReleased })
      .then(all { assert(waiting == false and active == 1), assert(safety), tick })
      .then(all { assert(idle == 1 and active == 2), exited(0) })
      .then(end(Finished))
      .then(all { assert(verdict == Pass), assert(safety), late("a", Passed) })

  // A holder inside the run's own tree is a deadlock: the run does not wait,
  // its clocks run, and it stalls.
  run ownHolderDoesNotWaitTest =
    init.then(start).then(lockBlocked(false)).fail()

  run deadlockedRunStallsTest =
    init.then(start).then(tick).then(tick)
      .then(all { assert(idle >= STALL and not(waiting)), assert(safety), lockBlocked(false).fail() })

  // The ceiling ends the wait: errored, never a pass.
  run lockWaitCeilingKillsTest =
    init.then(start).then(lockBlocked(true))
      .then(tick).then(tick).then(tick)
      .then(all { assert(waited == CEILING), assert(safety), lockWaitExceeded })
      .then(all { assert(verdict == Error and lockKilled and status == Aborted), assert(safety), late("a", Passed) })

  // At the ceiling time no longer passes: the only way on is the kill.
  run lockWaitTimeStopsAtTheCeilingTest =
    init.then(start).then(lockBlocked(true))
      .then(tick).then(tick).then(tick).then(tick).fail()

  // Before the ceiling the run is not killed for it.
  run lockWaitBelowTheCeilingIsNotKilledTest =
    init.then(start).then(lockBlocked(true)).then(tick).then(lockWaitExceeded).fail()
}
