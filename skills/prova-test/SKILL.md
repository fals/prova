---
name: prova-test
description: Runs and fixes tests through prova with fast feedback and memory of past runs. Use whenever running, debugging or fixing tests in a project that has prova.toml or a prova section in AGENTS.md, instead of running test commands directly.
---

# Test loop with prova

Never run the raw test command. Never wrap tests in `timeout` or wait on a
long command. prova records every run and returns as soon as something
needs attention.

## Loop

1. One command per intent. Start the run and wait for what you need:

   ```sh
   prova run <suite> --until first-failure   # returns on the first failure, a slow test, a stall, or the end (30 s budget; 65 s when the command is a container client such as docker run, and the line it prints says so)
   prova run <suite> --until done            # the result (budget 9 min, under a tool call's usual limit)
   ```

   A first failure or a slow test ends the wait with the run still going:
   prova exits 5 (not 1), the block shows FAILING and the failure, and
   `next:` offers three choices (the real line):

   ```
   next: fix and rerun, or `prova cancel 3fa9`; `prova wait 3fa9 --after 14` to keep watching
   ```

   - Fix the failure and rerun (the run goes on meanwhile, or cancel it).
   - `prova cancel <run>` stops it when you already know enough.
   - `prova wait <run> --after N` keeps watching: it returns the events
     after number N (the line gives the N the block ended at), so it
     reports the next failure, a slow test, a stall or the end, and not the
     failure you just read again.

   Only a finished run's exit code is the verdict. A stall exits 3.

   When the budget ends first, prova exits 5 and prints the one command to
   continue (`next: prova wait <run> --until done`): run exactly that, once
   per tool call. Never wrap prova in shell loops, pipes, `sleep` or output
   parsing: every intent has a command, and `--json` gives one object when
   you need fields.

   Read prova's output whole: never pipe it through `grep`, `head`, `tail`,
   `cut` or similar. It is already short (a passing run is three or four
   lines), failures come first, and it ends with warnings, notes and the
   `next:` command; filtering drops exactly those, so a warning, a note or
   the command to continue goes unseen. Need one thing? Ask prova for it:
   `prova status <run>`, `prova output <run> --tail N`,
   `prova history <test>`. Do not script over `--json` either: read it
   whole. A view you need is missing? Say so (a prova bug); do not build it
   with a script. In Claude Code, `prova init` installs a `prova guard`
   hook that blocks prova output piped into other commands or sent to a
   file or `/dev/null` (`prova run unit > out.txt`, `>/dev/null 2>&1`: the
   final block is the result, so read it whole; `prova output <run>` has the
   log, `prova exp export <name> --output f` the evidence; `2>&1` is fine),
   reads of
   `prova.db` and `catalog.db`, and a `prova.toml` suite's command run without
   prova (so only once `prova.toml` exists: adopt first); its message names the
   command to use. If your tool calls are shorter than 9 minutes, pass
   `--max-wait`. While it waits, prova prints each new failure as it happens on stderr; a
   person at a terminal also sees a live line (elapsed time, counts, the
   running test or the command's last output), and a log gets one line
   every 30 s instead. The result is on stdout.
   Use `--detach` only to do other work meanwhile; then
   `prova wait <run>` (or `--until done`).

   Several suites? Name them all in one command, never a shell loop:

   ```sh
   prova run small medium lint --until done   # one line per suite; the full output only for one that did not pass
   ```

   Suites run one after another, and the exit code is the worst of them
   (4, then 3, then 1, then 5, then 0). `--until first-failure` stops at the
   first suite that fails and names the suites it did not run; `--until
   done` goes on past a failed suite, but a stall or an infrastructure error
   ends the wait. The budget is shared by the whole batch. When it ends
   early, the last line is `next: prova wait b-<id>`: that one command waits
   for the suite still running and then runs the rest, in the worktree the
   batch started in, with the `--until` it started with (giving another is a
   usage error). `prova status b-<id>` shows the batch again.

   The output is one block, in a fixed order: the headline first (the
   verdict or state, the run id, the suite, the counts), then failures,
   warnings and notes, and `next:` last. What the run itself printed comes
   before the headline, and only when the run did not pass. A run that
   stalled reads `STALLED (still running, no verdict)`: it has no result
   yet; do not report it as a pass or a failure. Its `next:` is the wait
   command. A worked example:

   ```text
   $ prova run small medium lint --until done
   FAILED  batch b-7788671b  1 of 3 suites did not pass
   PASSED  suite small  run e0f60fb1  135ms  exit 0  2 passed, 0 failed
   FAILED  suite medium  run 902b8c06  197ms  exit 101  1 passed, 1 failed
   PASSED  suite lint  run 2148557a  67ms  exit 0
   FAILED  run 902b8c06  suite medium  197ms  exit 101  tests: 1 passed, 1 failed, 0 errored, 0 skipped
   command: `sh medium.sh`  level recognized output  code nogit
     FAIL store::loads [first time seen: no history yet]: thread panicked at src/store.rs:41:9: assertion failed: left == right
   next: prova output 902b8c06 --tail 200
   ```

   Exit 1. The suites that passed take one line each; only `medium` is
   shown in full. One suite looks the same, minus the batch and suite lines
   (`PASSED  run 7e3230d1  suite small  206ms  exit 0  tests: 2 passed, ...`
   then `next: done`).

   When every suite passed but one with a warning, the batch headline
   counts them: `PASSED  batch b-...  1 passed, 1 passed with warnings`;
   read the warnings below it.

   Many worktrees share one prova home. `prova status` lists the runs of the
   worktree you are in and says so on its first line; `prova status --repo`
   lists every worktree's; `last` (`prova status last`, `wait last`, `output last`)
   is the newest run of your worktree. A run is compared with the last passing run of its
   own worktree; with none, with the newest pass of another worktree whose
   commit is an ancestor of yours, and a `note:` says which. With neither,
   nothing is compared, and the note says that too. A test's history is shared
   by every worktree.

2. Read the result. Each failure carries a label; these change what you do
   next:

   - `[new failure]`: the test passed before and fails now. Likely your
     change.
   - `[first time seen: no history yet]`: prova cannot tell whether your
     change caused it. Run the suite once before changing code to get a
     baseline.
   - `[has not passed yet]`, `[failed Nx before]`: already failing before
     your change.
   - `FLAKY` or `likely FLAKY`: the same code both passed and failed. Do not
     chase it as your bug; confirm with `prova history <test>` and report it.
   - `SLOW`, or a stall: cancel, or keep waiting if it is expected.
   - `WAITING (on a lock; not stalled)` with `waiting: lock held by pid N
     (<command>)`: a process of the run is blocked on a file lock that a
     process outside the run holds (another agent's machine lock, say). The
     run is not hung: its stall and kill clocks are paused. Do nothing but
     keep waiting: run the printed `next:` command, once per tool call. Do
     not `prova cancel`, do not grep for the run id, and do not take it for
     a result: it has none yet. `--until done` goes on waiting through it,
     within `--max-wait`. If the holder never lets go, the run is killed
     after `lock_wait_max` (4 times `kill_after` unless the suite sets it in
     `prova.toml`) and ends errored with `detail: lock held by pid N`: that
     is the holder's problem, not a test failure. When no pid is named, the
     holder is in another container or a lock prova cannot attribute
     (still waiting). A stall that is not a lock wait still exits 3.
     Linux only; a lock polled in a loop (`flock -n`, a `mkdir` lock) is
     not seen and reads as a stall (docs/scope.md).
   - `UNFINISHED`, `[run cancelled or aborted: ...]`: the run did not
     finish; no evidence about the code.
   - `PASSED` is exit 0 and nothing else: the exit code is the verdict
     (ADR 0041); any other exit is `FAILED`, and exit 126 or 127 (the
     command could not run) is `ERRORED`. What prova reads in the output
     never changes it. When failures were reported while the command exited
     0, the headline says so: `PASSED (exit 0; 2 failures reported: see
     note)`: the run still passed, and the `note:` gives the likely cause (a
     pipe, `|| true`) and the fix. `warning:` lines under a pass (a known flaky test
     passed, tests missing since the last pass, a retry) are about the
     tests' history: read them before reporting "tests pass".
   - `note: no test was observed: this verdict rests on the exit code
     only`: the output named no test. Fine for a script; for a test suite
     make it show its tests (see the `prova-<language>` skill). A script
     that prints its own success line: make its exit code say it, for
     example `run = "scripts/boot.sh | grep -q '^boot: ok$'"` in
     `prova.toml` (suite commands run with `pipefail`). Do not grep
     `prova output` for it. The old `pass = ` and `fail = ` keys are gone
     (exit 2 naming the key).
   - `note: N failing test(s) were reported in the output, but the command
     exited 0, so the run passed` (the place is `in the output` or `in a
     result file (<path>)`): likely a pipe without pipefail inside a script,
     `|| true`, make's `-` prefix or `; exit 0` around the runner. The
     verdict is the exit code, which was 0; read the failure as real. Call
     the runner directly in a suite of `prova.toml`; `prova adopt` proposes
     one named `direct` behind make, a script or npm. Other notes of this kind: the
     selection matched nothing, a process was left running, every test
     seen passed while the command failed.
   - `note:` lines say what prova could not see (e.g. quiet output hides
     passing tests). Take them seriously: flaky detection depends on it.

   Every other label and warning is explained in
   [references/results.md](references/results.md).

   Exit codes: 0 passed, 1 test failure, 2 usage error, 3 stall/killed,
   4 prova or infrastructure error (also: the test command could not start),
   5 still running (also while a first failure or slow test is shown; run the printed `next:` command).

3. React immediately: fix the first failure while the run continues, or
   `prova cancel <run>`. On `SLOW` or `STALLED`, decide: cancel, or keep
   waiting if expected. On `WAITING`, keep waiting.

4. Rerun only what failed: `prova run <suite> --select <test name>`. To
   check whether a test is flaky, run it several times in one command:
   `prova run <suite> --select <test> --repeat 5` prints each test's tally
   (`FLAKY ...: failed 2 of 5`). `--repeat` runs each run to its end within
   one budget (9 min, or `--max-wait`); `--until done` may be added, other
   `--until` values may not.

5. When green, run the whole suite once more. Before calling a failure
   new or flaky, check `prova history <test>`.

## Worked example: a suite behind another agent's machine lock

The suite's command takes a lock the whole machine shares
(`flock -x /var/lock/qemu.lock make test`), and another agent holds it.
prova names the lock and its holder instead of calling the run stalled:

```
$ prova run ci --until done --max-wait 3s
run 270129ba  suite ci  `flock -x /var/lock/qemu.lock make test`
WAITING (on a lock; not stalled)  3.0s  level so far opaque (run outcome only)  code nogit
waiting: lock held by pid 2331410 (flock -x machine.lock sleep 6), for 2.4s; the stall and kill clocks are paused: keep waiting
next: prova wait 270129ba --until done
```

Exit 5, as for any run still going. Run the `next:` command as printed (it
waits again, `--max-wait` or the 9 min budget). When the holder lets go the
run proceeds and the same command returns its verdict:

```
$ prova wait 270129ba --until done
run 270129ba  suite ci  `flock -x /var/lock/qemu.lock make test`
PASSED  5.7s  exit 0  level opaque (run outcome only)  code nogit
note: no test was observed: this verdict rests on the exit code only
next: done
```

(The note is there only because this demo suite prints no test; a suite
that shows its tests ends `PASSED` with their counts.)

A holder that never lets go ends the run, bounded by `lock_wait_max`:

```
$ prova run ci --until done
run 6e0f749f  suite ci  `flock -x machine.lock make test`
ABORTED  2.6s  level opaque (run outcome only)  code nogit
detail: lock held by pid 2334830: waited 2.1s, past lock_wait_max 2.0s
next: prova output 6e0f749f --tail 200
```

Exit 3 or 4: nothing failed, nothing ran; ask whoever owns pid 2334830, or
raise `lock_wait_max` in the suite and run again.

## Useful

- `prova status` recent runs of this worktree (`--repo`: every worktree of the repository); `prova status <run>` one run; `prova status <batch>` one batch.
- Commands other tools have do not exist here, and prova says the real one
  (exit 2): `prova show`, `runs`, `report` are `prova status [run]`;
  `prova list` is `prova status` (runs) or `prova exp list` (experiments);
  `prova log`, `logs` are `prova output <run>` (or `prova exp log <name>`);
  `prova results` is `prova status <run>`; `prova rerun` is `prova run
  <suite> --select <test>`; `prova test` is `prova run <suite>`;
  `prova compare` is `prova diff <base> <head>`; `prova exp show` and
  `prova exp compare` are `prova exp status <name>`.
  ```
  $ prova show last
  prova: error: `prova show` is not a command: a run's result is `prova status [RUN]`; its output is `prova output [RUN]`
  ```
- `prova output <run> --test <name>` prints a failing test's own output
  (stack trace, captured output); `prova output <run>` prints the run's kept
  excerpt (first lines, error blocks, last lines). While the run is still
  going, `prova output <run>` shows everything printed so far.
- `prova diff <run-a> <run-b>` newly failing, fixed, slower tests; a known
  flaky test that changed is listed apart (`changed, but known flaky`), never
  as fixed.
- `prova flaky` known flaky tests (same code, same suite, different results; a pass on edited code and a failure on clean code is a change, not flakiness); `prova quarantine add <test> --reason ...`
  names one in the open (listed in every run, expires). It never makes a
  run pass: a quarantined failure still fails the run. `prova slowest` the slowest tests (p50, p95).
  `prova sizes` how many tests of each size,
  and what made each medium or large one so ("started postgres", "1 local
  socket"). `prova history <test>` shows its `size:` and why; `small?`
  means nothing more seen in fewer than 3 runs, `medium or less` that prova
  could not isolate it and its run used that much (named). Sizes come from
  what tests use, never from duration; small is "nothing more seen", and
  sleeps and timers are invisible to prova.

## Writing tests

Write the smallest test that can fail for the right reason. A test's size
is what it is allowed to use, never how long it takes (Software Engineering
at Google, ch. 11; ADR 0025):

| Size | Processes | Network | Also |
|---|---|---|---|
| small | one (the test's own) | none | no disk, no sleep, no blocking calls |
| medium | several, one machine | `localhost` only | a local database, temp files |
| large | any | other hosts | full-system, end-to-end |

- A fast test that starts a database or a server is medium, not small.
  A slow pure computation is small.
- Size is not scope. "Unit", "integration" and "end-to-end" say how much
  code a test covers; size says what it runs on. A unit test that talks to
  a local database is medium; an integration test of two in-process
  components is small.
- Use medium or large only with a one-line reason the test needs it.
- Never use sleep to wait for something; wait on a condition with a
  bound.
