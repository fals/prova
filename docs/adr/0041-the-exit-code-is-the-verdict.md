# 0041: The exit code is the verdict

Status: Accepted (2026-12-11). Supersedes [0017](0017-no-false-passes.md) §1 to §3 (output that turns an exit 0 into a failure) and [0040](0040-output-an-agent-reads-whole.md) §5 (declared `pass`/`fail` patterns, which were never released). Amends [0004](0004-liveness-and-fail-fast.md) §8 (a new exit code, 6) and [0038](0038-same-content-same-code-and-stricter-outcomes.md) (a pass while the command's processes still run). Issue #171.

## Context

ADR 0017 let what prova reads in the output decide a verdict. A framework
summary that disagreed with exit 0, result files found after the run, and
then the declared `pass`/`fail` patterns of 0040 §5 could each turn the
command's exit code around.

Three release-candidate rounds of 0.4.0 found false verdicts from these
readers, each in a new shape:
- a `pass` pattern matched make's echo of the recipe line, or a `set -x`
  trace, while the tests failed;
- an anchored `^.*` pattern matched the same echo;
- a suite read result files that its own fixtures had written, or files
  in an agent's worktree, a clone, or a submodule nested under the root,
  and failed with exit 0;
- skipping linked worktrees then skipped a submodule inside one, and a
  real failure passed.

Free text has no complete map of who can print it, where and when, so
every fix left siblings (AGENTS.md, "Enumerate before building").

No mainstream framework (libtest, go test, pytest, jest, vitest,
JUnit/Maven, dotnet test) exits 0 when one of its own tests fails. A
failure is hidden from the exit code only by the wrapper or by a run
that tested nothing:
- a pipe without pipefail (`go test ./... | tee log`);
- make's `-` prefix, or `|| true`;
- an `if` around the command;
- a selection that matched no test (`cargo test nosuch` and
  `go test -run Nosuch` exit 0).

Those are cases of missing evidence, not of a second verdict.

## Decision

1. **The command's exit code is the verdict.** Exit 0 is PASSED and any
   other exit is FAILED. No output, summary, result file or pattern turns
   one into the other. prova's own endings keep their meaning:
   - a cancel;
   - a kill for `kill_after`, a stall kill, or `lock_wait_max`;
   - a command that could not run (126, 127);
   - a run still going when the wait ends.
2. **Output is evidence, and evidence only qualifies a pass.** What prova
   reads still gives test detail, the first failure while the run goes on,
   history, flakes, stalls and lock waits. It also decides one thing: whether
   an exit 0 is *verified*. A pass is unverified when the command's success
   is not backed by what it showed:
   - no test was seen;
   - a test was seen failing or erroring, in the output or in a result file
     from this run;
   - the framework's summary disagrees with the tests seen or reports
     failures;
   - a selection was given and no selected test was seen;
   - processes the command started were still running when it exited
     (0038).

   An unverified pass reads `PASSED (unverified: <reason>)` and prova exits
   **6**. An agent that reads only the exit code cannot take it for a
   clean pass, and one that reads the block sees why.
3. **Weak evidence is a warning, not an unverified pass.** A pass that has
   its evidence but with something that weakens it exits 0, as `PASSED
   (with warnings)`, and lists the warnings. This covers a known flaky test
   that passed, a quarantined test, or tests from the last passing run that
   did not run this time. `verified` in `--json` is `false` only for the
   cases of §2.
4. **No declared patterns.** The `pass` and `fail` keys of `prova.toml`
   are removed. An opaque suite that exits 0 reads `PASSED (unverified: no
   test was seen; the verdict is the exit code)` and exits 6, which is #163
   pattern 4's request: the verdict follows the suite's own exit, and its
   own success line is in the kept output.
5. **Exit codes.** 0 passed (verified), 1 failed, 2 usage, 3 stalled or
   killed, 4 infrastructure, 5 still running, 6 passed but unverified. A
   batch exits with the worst of its suites, in the order 4, 3, 1, 6, 5, 0.

### Scenario matrix

The rows are how the command ended. The columns are the evidence seen.

| Ended | Tests seen, none failed, summary agrees | No test seen | A test failed or errored (output or result file) | Summary disagrees | Selection given, none seen | Processes left running |
|---|---|---|---|---|---|---|
| exit 0 | PASSED, 0 (warnings, if any, still 0) | PASSED unverified, 6 | PASSED unverified, 6 | PASSED unverified, 6 | PASSED unverified, 6 | PASSED unverified, 6 |
| exit 1..125, or a signal not from prova | FAILED, 1, noting that the tests seen passed | FAILED, 1 | FAILED, 1 | FAILED, 1 | FAILED, 1 | FAILED, 1 |
| exit 126 or 127 (could not run) | ERRORED, 4 | ERRORED, 4 | ERRORED, 4 | ERRORED, 4 | ERRORED, 4 | ERRORED, 4 |
| ended by prova (cancel, kill_after, stall kill, lock_wait_max) | unchanged: 3 or 4 | same | same | same | same | same |
| still running when the wait ends | RUNNING, 5 | 5 | 5 | 5 | 5 | 5 |

Where evidence comes from never changes the verdict. That covers result
files from a fixture, an agent worktree, a clone or a submodule, and a
command echo or a trace. Such a source can at most mark an exit 0 as
unverified, and only when it looks like a failed test of this run. The
search for result files keeps the same rules as before (`docs/scope.md`).

## Consequences

- The run lifecycle's `decide` in `spec/run.qnt` takes the exit code alone
  for the outcome, and gains `verified` from the evidence. Its invariants
  are "outcome follows exit" and "verified only with evidence". Trace
  replay checks both.
- Exit 6 is new. Scripts that treat any non-zero exit as a failure will
  treat an unverified pass as one. Before this, an unverified pass exited 0.
- `go test ./... | tee log` with a failing test exits 6, not 1. Its
  failing test is still listed first.
- Experiments are unchanged: a trial already counts by its exit code. The
  oracle check of 0020 §1 is about which checks ran, not a run verdict,
  and stays.

## Alternatives

- **Keep the readers and fix each shape.** Three rounds showed the shapes
  do not end.
- **Exit code only, with an unverified pass exiting 0.** Simpler, but an
  agent that reads only the exit code would take a swallowed failure for
  a pass.
