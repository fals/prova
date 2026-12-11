# 0041: The exit code is the verdict

Status: Accepted (2026-12-11). Amended 2026-12-11 before release, owner approval: adopt does not read scripts for swallowing; it always proposes the runner directly behind a wrapper, and the skill teaches the model to read the chain (§4). Also amended 2026-12-11 before release, with the owner's approval: §1 a wait that ends early (first failure, slow test) exits 5, only a stall exits 3; §3 pipefail applies to a command string run through a shell, not to argv commands; §4 `if` is not detected. Supersedes [0017](0017-no-false-passes.md) (output that changes or qualifies a verdict) and [0040](0040-output-an-agent-reads-whole.md) §5 (declared `pass`/`fail` patterns, never released). Amends [0038](0038-same-content-same-code-and-stricter-outcomes.md) (a pass while the command's processes still run) and [0013](0013-black-box-adoption.md) (what a fidelity level may conclude). Issue #171.

## Context

ADR 0017 let what prova reads in the output decide a verdict. A framework
summary that disagreed with exit 0, result files found after the run, and
later the declared `pass`/`fail` patterns of 0040 §5 could each override
the command's exit code, or mark a pass "unverified".

Three release-candidate rounds of 0.4.0 found false verdicts from these
readers, each in a new shape:
- a `pass` pattern matched make's echo of the recipe line, or a `set -x`
  trace, while the tests failed;
- `^.*` matched the same echo;
- result files written by a suite's own fixtures, by an agent's worktree,
  by a clone or by a submodule turned an exit 0 into FAILED;
- skipping linked worktrees then skipped a submodule inside one.

Free text has no complete map of who can print it, where and when, so
every fix left siblings (AGENTS.md, "Enumerate before building").

No mainstream framework (libtest, go test, pytest, jest, vitest,
JUnit/Maven, dotnet test) exits 0 when one of its own tests fails. A
failure is hidden from the exit code only by the command around the
framework:
- a pipe without pipefail;
- make's `-` prefix, or `|| true`;
- `; exit 0`.

Those are defects of the command, and they are fixed in the command, not
guessed around in the output.

## Decision

1. **The command's exit code is the verdict.** Exit 0 is PASSED (prova
   exits 0). Any other exit is FAILED (prova exits 1), and so is a signal
   that prova did not send. prova's own endings keep their codes:
   - a command that could not run (126, 127): 4;
   - a cancel, a `kill_after` kill, a stall kill, or `lock_wait_max`: 3 or
     4, as before;
   - a run still going when the wait ends: 5. That includes a wait that
     returns early because of what is happening in a run that has not
     ended: `--until first-failure` after a first failure (the block shows
     FAILING and the failure, `next:` is the wait command), and a slow test
     the runner reported. Only a stall, which is prova's own liveness check
     on process activity (ADR 0040), exits 3.

   Nothing prova reads changes a verdict. That covers output, a framework
   summary, result files, a selection that matched nothing, and processes
   left running. There is no "unverified" pass and no exit 6.
2. **Output is detail, never a verdict.** What prova reads gives:
   - the tests and their failures, with the first failure while the run
     goes on;
   - per-test history, flakes, slow tests, stalls and lock waits.

   When it adds something about the run, it is a note in the block, and
   the verdict and exit code stay the same. Examples:
   - no test was seen;
   - a selection matched nothing;
   - the framework reported failures while the command exited 0;
   - processes were still running at exit.

   A note about failures reported under exit 0 names the likely cause (a
   pipe or `|| true`) and the fix, without failing the run.
3. **prova keeps pipes honest.** prova runs a suite's command, or a command
   given after `--`, with `bash -o pipefail -c` when bash is on `PATH`.
   Otherwise it runs it with `sh -c` after `set -o pipefail` when that
   shell supports it, and without pipefail when it does not, saying so in a
   note. This applies to a command string that prova hands to a shell (a
   suite's `run`). A command given as argv after `--`
   (`prova run -- sh -c 'a | b'`) is run as given, with no shell of
   prova's, so no pipefail is added; a pipe inside it, inside a script or
   inside a Makefile recipe is the command's own (step 4). A bash that
   stands in for `sh` is the same shell: `BASH_ENV` is sourced, exported
   functions are inherited and `echo` escapes follow bash, which a plain
   `sh` does not do.
4. **The adopt skill fixes the command, not the output.** `prova adopt`
   does not read scripts, Makefiles or npm scripts for anything that
   swallows an exit code (amended 2026-12-11: the reader gave false
   findings three rounds running, and shell text has no complete map).
   Instead:
   - whenever a proposed suite reaches the test runner through make, a
     script, npm/yarn/pnpm or any wrapper, adopt always also proposes a
     suite, `direct`, that calls the detected test runner itself (never
     another step such as `go vet`), with one fixed line of why: "a wrapper
     can hide the runner's exit code (a pipe, `|| true`, make `-`); this
     suite calls the runner directly". It does not claim the wrapper
     swallows anything;
   - the prova-adopt skill gives the model a checklist with worked examples
     to read the chain from `prova.toml` down to the runner and fix or
     bypass what swallows (a pipe without pipefail, `|| true`, `; exit 0`,
     make's `-`, `-i`, `-k`, `.IGNORE`, `if` without a failing else), and
     what is fine (`exit $${PIPESTATUS[0]}`, `set -o pipefail`, a step that
     is not the runner);
   - the user's own scripts are left alone (0013); a change to them is only
     a suggestion to the user;
   - the live signal is the run note of section 2: failures reported while
     the command exited 0.

   No configuration key is needed, so the `pass` and `fail` keys are
   removed.

5. **Exit codes.** 0 passed, 1 failed, 2 usage, 3 stalled or killed, 4
   infrastructure, 5 still running. A batch exits with the worst of its
   suites, in the order 4, 3, 1, 5, 0. `verified` in `--json` is removed, and `prova adopt --verify` says `select_checked` (it checks a select template, not a verdict).

### Scenario matrix

The rows are how the command ended; the verdict and prova's exit code
depend on nothing else. The evidence is listed across:
- tests seen, none failed;
- no test seen;
- a test seen failing (output or result file);
- the summary disagrees;
- a selection matched nothing;
- processes left running.

For each row, a note is added where the evidence says something the
verdict does not.

| Ended | Verdict, prova exit | Notes |
|---|---|---|
| exit 0 | PASSED, 0 | no test seen; failures reported while exiting 0 (with the likely swallowing and its fix); selection matched nothing; processes left running |
| exit 1..125, or a signal prova did not send | FAILED, 1 | tests seen all passed while the command failed |
| exit 126 or 127 | ERRORED, 4 | why it could not run |
| exit 126 or 127 after tests were seen | ERRORED, 4 | the detail says how many tests were seen, not "no test ran" |
| exit 141, or killed by signal 13 (SIGPIPE) | FAILED, 1 | a reader of the output closed the pipe early (`\| head`); drop the pipe, prova keeps the output |
| ended by prova (cancel, kill_after, stall kill, lock_wait_max) | as before: 3 or 4 | what was running |
| still running when the wait ends | RUNNING, 5 | progress |
| wait ended by a first failure, run still going | RUNNING, 5 | FAILING and the first failure; `next:` is the wait |
| wait ended by a slow test, run still going | RUNNING, 5 | the slow test |
| wait ended by a stall | STALLED, 3 | idle time; prova's own check |

Pipefail injection, for a pipe in the command string:

| Shell available | Pipefail | Note |
|---|---|---|
| bash on `PATH` | `bash -o pipefail -c` | none |
| no bash; `sh` supports `set -o pipefail` (busybox ash, dash 0.5.12+, zsh as sh) | `set -o pipefail` | none |
| no bash; `sh` refuses `set -o pipefail` | none | "pipes in this command can hide a failing exit: install bash or remove the pipe" |

## Consequences

- prova's verdict is the command's: deterministic, and the same for every
  framework and level.
- The code that let output decide verdicts goes away: contradictions,
  result-file failures that override exit 0, declared patterns,
  "unverified" passes, and the `verified` flag. The recognisers stay, for
  detail and history.
- `go test ./... | tee log` in `prova.toml` now fails when a test fails,
  through pipefail. The same pipe inside a Makefile passes with a note, and
  `prova adopt` proposes the runner called directly.
- A selection that matched nothing passes with a note, as `cargo test`
  does.
- The run lifecycle's `decide` in `spec/run.qnt` takes the exit code
  alone, with the invariant "outcome follows exit". Trace replay checks it.
- Tests prove the premise: for each supported framework, from real output,
  a failing test makes the runner exit non-zero. They also prove that
  pipefail is applied (`false | true` in a suite fails), and that the
  shell fallback says so.
- Experiments are unchanged: a trial already counts by its exit code.

## Alternatives

- **Keep the readers and fix each shape.** Three rounds showed the shapes
  do not end.
- **Exit code, plus exit 6 for an unverified pass.** This keeps part of
  the evidence code, and with it a second verdict channel. The owner chose
  the pure exit code; the notes in the block carry what was seen.
