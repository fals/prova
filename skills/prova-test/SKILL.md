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

   When the budget ends first, prova exits 5 and prints the one command to
   continue (`next: prova wait <run> --until done`): run exactly that, once
   per tool call. Never wrap prova in shell loops, pipes, `sleep` or output
   parsing: every intent has a command, and `--json` gives one object when
   you need fields.

   Read prova's output whole: never pipe it through `grep`, `head`, `tail`,
   `cut` or similar. It is already short (a passing run is about six
   lines), failures come first, and it ends with warnings, notes and the
   `next:` command; filtering drops exactly those, so an unverified pass or
   the command to continue goes unseen. Need one thing? Ask prova for it:
   `prova status <run>`, `prova output <run> --tail N`,
   `prova history <test>`. Do not script over `--json` either: read it
   whole. A view you need is missing? Say so (a prova bug); do not build it
   with a script. In Claude Code, `prova init` installs a `prova guard`
   hook that blocks prova output piped into other commands, reads of
   `prova.db` and `catalog.db`, and a `prova.toml` suite's command run without
   prova (so only once `prova.toml` exists: adopt first); its message names the
   command to use. If your tool calls are shorter than 9 minutes, pass
   `--max-wait`. While it waits, prova prints each new failure as it happens on stderr; a
   person at a terminal also sees a live line (elapsed time, counts, the
   running test or the command's last output), and a log gets one line
   every 30 s instead. The result is on stdout.
   Use `--detach` only to do other work meanwhile; then
   `prova wait <run>` (or `--until done`).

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
   - `PASSED (unverified: ...)` with `warning:` lines: the command succeeded
     but proved little (no test observed, tests skipped, stale results). Do
     not report "tests pass"; read the warnings and make the suite run its
     tests.
   - `PASSED (unverified: verdict from exit code only, no test seen)`: the
     run showed prova no test, so exit 0 is all that backs it. If the
     command prints its own success line (`boot-qwen: ok`), do not grep
     `prova output` for it: declare it in the suite, `pass = "<regex>"`
     (and `fail = "<regex>"` for a failure line), in `prova.toml`. The
     next run says `PASSED`, quotes the line (`note: pass pattern matched:
     "boot-qwen: ok"`; anchor it `^...$` and pick a line only success
     prints, since any line from any process counts), and fails with `detail: pass pattern not seen` when
     the line is missing, however long the log. `fail = ` matches fail the
     run even at exit 0 (`detail: fail pattern matched: "..."`). See
     `prova-adopt`.
   - `note:` lines say what prova could not see (e.g. quiet output hides
     passing tests). Take them seriously: flaky detection depends on it.

   Every other label and warning is explained in
   [references/results.md](references/results.md).

   Exit codes: 0 passed, 1 test failure, 2 usage error, 3 stall/slow/killed,
   4 prova or infrastructure error (also: the test command could not start),
   5 still running (run the printed `next:` command).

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
PASSED (unverified: verdict from exit code only, no test seen)  5.7s  exit 0  level opaque (run outcome only)  code nogit
warning: no test was observed: this verdict rests on the exit code only
next: done, but this pass is unverified: act on the warnings above
```

(The pass is "unverified" here only because this demo suite prints no test;
a suite that shows its tests ends `PASSED` with their counts.)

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

- `prova status` recent runs; `prova status <run>` one run.
- `prova output <run> --test <name>` prints a failing test's own output
  (stack trace, captured output); `prova output <run>` prints the run's kept
  excerpt (first lines, error blocks, last lines). While the run is still
  going, `prova output <run>` shows everything printed so far.
- `prova diff <run-a> <run-b>` newly failing, fixed, slower tests; a known
  flaky test that changed is listed apart (`changed, but known flaky`), never
  as fixed.
- `prova flaky` known flaky tests (same code, same suite, different results; a pass on edited code and a failure on clean code is a change, not flakiness); `prova quarantine add <test> --reason ...`
  names one in the open (listed in every run, expires). It never makes a
  run pass or a pass verified: a quarantined failure still fails the run. `prova slowest` the slowest tests (p50, p95).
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
