# Reading a prova result: every label

Contents: [Failure history](#failure-history) ·
[Flaky tests](#flaky-tests) · [Run state](#run-state) ·
[Passes with warnings and notes](#passes-with-warnings-and-notes) · [Failed runs](#failed-runs) ·
[Notes and counts](#notes-and-counts)

## Failure history

- `[first time seen: no history yet]`: prova has never seen this test
  before (a new project, or a new test). It cannot tell whether your change
  caused it: run the suite once before changing code to get a baseline.
- `[new failure]`: the test passed before and fails now. Likely your
  change, unless the next hint says otherwise.
- `[has not passed yet]`, `[failed Nx before]`: it was already failing
  before; not caused by your change alone.
- `ERROR`: the test errored rather than failing an assertion.
- `last passed at tree:...`: the last code where it was green.
- A test's history is per suite: `make`, `default` and an ad-hoc `prova
  run -- ...` (its own suite, per command) each keep their own, and the
  same test run another way starts with none (`first time seen`).
  `prova history <test>` lists one entry per suite.

## Flaky tests

- `FLAKY` or `likely FLAKY: suite passed on this exact code before`: the
  same code both passed and failed, in the same suite (or the same ad hoc
  command). Do not chase it as your bug; confirm with `prova history
  <test>` and report it. A pass under another suite or command is not
  evidence: a failure that only one way of running the tests produces is a
  real failure there, not flakiness.
- `failed, then passed on a retry`: the run passes (a test's last attempt
  decides) with a warning: the test is flaky.
- `failing now: more failures in a row than its flakiness explains`: a
  test once flaky that has failed too many times in a row for its usual
  failure rate (3 for a rare flake, about 7 for a coin flip). Treat it as a
  real failure.
- `note: N known flaky test(s) passed this time`: the run is green, but
  those passes prove little. Say so when you report the suite green.
- `environment-dependent, not flaky`: the test passed on this code only
  with different environment variables (named), in at least two passes and
  two failures; find which one matters.
- `warning: N known flaky test(s) did not run: ...`: the command left a
  known flaky test out (an exclude filter, a narrower suite). That is not a
  pass of it, and the run carries the warning. To mark a known flaky test in the
  open instead, `prova quarantine add <test> --reason "..."` (expires in 14
  days, `--days N` up to 90): it still runs and keeps its history, and every
  summary lists it as `quarantined: <test> <result> (<reason>; expires in
  Nd)` (`not reported` when the run gave no per-test results or was cut
  short, `not seen (quiet output)` when quiet output hides passing tests).
  **A quarantine never turns a failed run green, and never makes a pass
  look better:** a run where it fails still fails (exit 1); when every
  failing test is quarantined the run says `every failing test is
  quarantined: <test>` and nothing more, since what did not run or ran out
  of sight prints nothing. A quarantined test that passes is still a known
  flaky test passing (a pass with a warning), and one left out of the command
  is still warned about. What it does change: `--until first-failure` does
  not stop for a failure already known. `prova quarantine list` and `remove`
  manage it. When tests of several places share a name (two crates'
  `tests::flaky`, two Go packages, two pytest or Vitest files), the run
  names the place (`FAIL tests::flaky (geo)`), and `prova quarantine add
  <test> --in <place>` names which (a crate, `ex/a`, `tests/test_calc.py`);
  a parent's quarantine does not cover a subtest first seen after it. A
  quarantine lives in this machine's prova store, not in the repository: CI
  and teammates do not see it. Do not quarantine a test that fails every
  time now; that is a real failure (`--repeat` says "broken, not flaky"
  when a quarantined test failed in every run). The fix for a flaky test is
  fixing it, or leaving it out of the command with a reason everyone sees.
- `slow tests: a 1.5s, b 1.1s (prova slowest)`: the slowest tests of this run
  (1 s or more). `prova slowest [--suite S] [-n N]` lists p50 and p95 from
  history, worst first.

## Run state

- `UNFINISHED`: the test was still running when the run ended (cancel,
  kill); it says nothing about the code.
- `[run cancelled or aborted: no evidence about the code]`: the run did
  not finish (cancel, `--kill-after`, a dead supervisor). Tests it cut off
  are often failed by the cancel itself and count nowhere: cancelling a
  hung test does not make it flaky. Tests that finished before the cancel
  are real results and stay in history; a cut-short run says nothing about
  sizes.
- `SLOW`: over the test's budget; the line says where it came from (3x its
  usual time, the suite's default, or the test runner's own warning).
- A stall ends any wait, including a plain `prova run -- ...`: cancel it.
- `WAITING (on a lock; not stalled)`, `waiting: lock held by pid N
  (<command>)`: a process of the run is blocked on a file lock another
  process holds (a machine lock another agent took). Not a stall: its stall
  and kill clocks are paused, and `--until done` keeps waiting within
  `--max-wait`. Keep waiting (`next:`). `detail: lock held by pid N: waited
  ..., past lock_wait_max ...` ends the run errored when the holder never
  lets go. A holder of its own (the run deadlocked on itself) is still a
  stall. Linux only.
- `running now:` names the tests still running, with how long each has
  run (`TestHang (for 28.4s)`): one running far longer than it usually
  takes is the likely hang, before any budget says so. A suite with no
  declared size stalls after 20 s of no activity, and a test with no history
  is slow after 20 s: a hang is named within the first 30 s wait.

## Passes with warnings and notes

`PASSED` is exit 0 and nothing else (ADR 0041): the exit code is the
verdict, and nothing prova reads in the output changes it. When failures
were reported while the command exited 0, the headline carries a hint,
`PASSED (exit 0; 2 failures reported: see note)`: still a pass, with the
`note:` below saying why. A pass can still
carry two kinds of lines under it.

`note:` lines say what prova could not see or what looks wrong, and never
change the verdict:

- no test was observed (the verdict rests on the exit code only);
- failing tests were reported (in the output, or in a result file, named)
  while the command exited 0: likely a pipe without pipefail inside a
  script, `|| true`, make's `-` prefix or `; exit 0` around the runner;
  call the runner directly in `prova.toml` (`prova adopt` proposes a
  `direct` suite behind a wrapper);
- the selection matched nothing (`that test did not run`);
- a process the command started was still running when it exited;
- every test seen passed while the command failed (the failure is outside
  the tests: a build step, a lint, a coverage gate);
- a result file is incomplete (cut short, or its header counts more tests
  than it holds).

`warning:` lines are about the tests' history; the exit is unchanged:

- tests from the last passing run did not run or were skipped (`#[ignore]`,
  `@Disabled`, `skip`);
- a known flaky test passed, or did not run;
- a test passed only on a retry;
- results that are no evidence about the tests: a test reports (or always
  took) longer than the whole run, the results equal an earlier run's to
  the millisecond (stale files), the command used no CPU at all (printed,
  not run), another run in the same directory may have written the result
  files.

A warning that ends with "no evidence about the tests" keeps the run out of
every test's history.

`prova status` lists every pass as `passed`. Read the warnings and notes before
reporting "tests pass"; for a suite that shows no test, make it show its
tests.

`prova forget <run> --reason "..."` takes a run whose results were not real
out of every test's history (and the flaky labels it caused). A run that
failed before any test ran (a missing tool or SDK) says so and suggests it;
history lists such runs as `failed (no test seen)`.

## Failed runs

A run fails, even with exit 0, when:

- the framework or build tool says it failed (`BUILD FAILURE`, a crashed
  test JVM) or ran nothing (`detail:` names the reason);
- a test never finished;
- the suite's tests vanished since its last pass.

## Notes and counts

- `note:` lines say what prova could not see (e.g. quiet output hides
  passing tests). Take them seriously: flaky detection depends on it.
- `framework counted N` gives the framework's own count when its output
  hid individual tests.
- `(and N subtests, M failed)`: results nested under a test that reports
  its own (Go's `TestX/case` under `TestX`). The counts before it are
  tests; each subtest still has its own history and failure line.
- The run's output excerpt, when shown, comes first; prova's verdict
  (counts, failures, history, `next:`) always comes last.
