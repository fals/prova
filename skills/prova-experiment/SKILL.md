---
name: prova-experiment
description: Decides whether a change is better (faster, fewer steps, more accurate, less memory, any numeric objective) with a pre-registered protocol, interleaved trials and a statistical verdict, optionally gated by a formal specification. Use for optimisation, benchmarking (go test -bench, criterion, pytest-benchmark, Vitest bench, JMH, BenchmarkDotNet), algorithm comparisons, load tests, or any "is it better" question, instead of timing or eyeballing runs by hand.
---

# Experiments with prova

One run proves nothing, and neither does a run you chose after seeing
several. prova fixes the question first, runs baseline and candidate
interleaved, and decides with a rank test and a confidence interval.

Terms: a *variant* is one version of the code (the baseline, or a recorded
candidate); the *best* is the variant later candidates are compared against;
an *arm* is one variant's side of a comparison (its checkout and trials).

## Before starting: is it the right question?

- What does "better" mean, as one number? Time per operation, accuracy on a
  frozen dataset, nodes expanded, retries, bytes allocated. Pick one primary
  metric; anything that must not get worse is a guardrail.
- What does "correct" mean? If the change touches an algorithm or a
  protocol, write the specification first (skill `prova-spec`) and register it
  with `--spec` and `--oracle`. A faster wrong answer must never win.
- What effect would matter? `--min-effect 5%` means a 4% gain is "no
  practical effect" and gets rejected. Choose it before measuring.

## 1. Find the metric

Run the workload once through prova to see what it can read:

```sh
prova exp metrics -- go test -run '^$' -bench CountPrimes -count 3 .
```

```
BenchmarkCountPrimes.ns_per_op       18348449.000 ns
wall_ms                              3625.753 ms
```

prova reads, from the workload's whole output:

| Source | Metric names |
|---|---|
| JSON lines `{"metric": "accuracy", "value": 0.93, "unit": "ratio"}` | as printed |
| `go test -bench` (median of `-count` repeats) | `BenchmarkX.ns_per_op`; `.bytes_per_op`, `.allocs_per_op` with `-benchmem`; custom `b.ReportMetric` units |
| criterion | `name.time_ns` (point estimate) |
| pytest-benchmark | `test_name.mean_ns`, `.median_ns` |
| Vitest bench | `name.mean_ns`, `name.hz` |
| JMH | `Class.method.ns_per_op` (time modes), `.ops_per_s` (throughput) |
| BenchmarkDotNet | `Method.mean_ns`; `.median_ns` when the summary table has a Median column |
| always | `wall_ms` of the whole command |

Times are normalized to nanoseconds, because tools switch units with speed.
For anything else (accuracy, steps, path cost), print a JSON line.

## 2. Declare before measuring

```sh
prova exp new <name> --hypothesis "<what you expect and why>" \
  --metric BenchmarkCountPrimes.ns_per_op --better lower --min-effect 5% \
  --trials 5 --max-trials 10 --warmup 1 -- <workload command>
```

- Baseline is `HEAD` (committed code); your change stays uncommitted.
  Commit anything else first (for example the files `prova init` wrote):
  a candidate is the whole working tree, so uncommitted files become part
  of every candidate's difference.
- `--better lower` or `--better higher`: say it for every metric you
  name (`higher` for accuracy, throughput, hit rate). Only `wall_ms` and
  the times and allocations prova's benchmark parsers report
  (`*.ns_per_op`, `*.time_ns`, `*.mean_ns`, `*.bytes_per_op`) go without,
  as lower. A metric reported in a unit like `MB/s` while lower counts as
  better gets a caveat. Report each metric in one unit: two units, across
  trials or within one, void the comparison.
- `--guardrail mem_kb:lower` (or `NAME:higher`) rejects a change that makes that
  metric worse, whatever the primary metric does. Every trial of both arms
  must report it, as often as the other arm and in one unit: a candidate
  that stops printing it, prints it twice or in another unit voids the
  comparison. An ACCEPT says when a guardrail did not show it held (its
  interval still reaches past the minimum effect) and when the trials
  took surely longer by prova's own clock: read those caveats.
- `--setup "npm ci"` runs once in each variant's directory before trials:
  the baseline worktree has no installed dependencies or build caches.
- `--spec spec/x.qnt --oracle "make conformance"`: see section 5.
- `--kill-after 2m` bounds one trial.
- By default a candidate may change anything except the files that decide
  the verdict: tests, benchmarks, build files and expected data
  (`*_test.go`, `test_*.py`, `conftest.py`, `pytest.ini`, `*.bench.ts`,
  `src/test/**`, `testdata/**`, `Makefile`, `go.mod`, `*.sh`, ...). A
  candidate that touches them is rejected unmeasured.
  `--change go.mod` (repeatable, globs) allows those paths;
  `--change primes.go --change-only` allows nothing else. `prova exp
  protocol <name> --change ...` works until the first trial.
- Specification files must be committed: `exp new` refuses a `--spec` file
  that differs from the baseline.
- The protocol freezes at the first trial. To change it, start a new
  experiment; never edit it after seeing data.

Workload rules: same inputs every trial (fixed seed, fixed dataset); exits 0;
prints the metric every trial. Native benchmark tools already repeat
internally: keep their own run short (a few seconds) and let prova repeat
trials, because prova's interleaving is what cancels machine drift.

Deterministic metrics (accuracy on a fixed set, step counts) are fine: equal
arms give p = 1, and constant but different arms are decided with the usual
minimum of five trials each. Keep `--trials 5` for them; more adds nothing.

## 3. Measure a candidate

```sh
<edit code>
prova exp candidate <name> --label <idea>   # records the working tree
prova exp run <name> --detach              # prints the comparison id, any warning, and next:
prova exp wait <name> --max-wait 30s       # short while running (exit 5); full report at the end
prova exp trials <name> --since <seq>      # the trials that finished since you last looked (follow its next:, which keeps the comparison)
```

`prova exp candidate` snapshots the working tree (a commit under
`refs/prova/candidates/`; your branch, index and stash are untouched). It
takes no commit: `prova exp candidate <name> HEAD` exits 2 and says so. To
measure a commit, record it with `--ref` (`prova exp candidate <name> --ref
<ref>`); to compare against a commit, make it the baseline when you create
the experiment (`prova exp new <name> --baseline <ref> ...`). Every
arm runs in its own checkout. Editing files afterwards does not change what is
measured; record a new candidate to measure the edit. Git-ignored files are not
in the checkout: rebuild them with the protocol's `--setup`.

## 4. Act on the verdict

The verdict line gives the test's estimated change (a time that drops is
negative; it lies inside its interval, and the table's test column shows
the same), the medians in their unit and their ratio (`improved:
estimate -97.3%, median 18.07 ms -> 480.0 µs (37.6x better)`), the
confidence interval of the change and p. A baseline median of 0 has no
relative change: the verdict is then REJECT, "not accepted", with that
reason (measure something that is not 0 at baseline). With few trials
the exact rank test has a floor (5 + 5 trials:
p cannot go below 0.0079); the verdict says when p is at it. `adjusted`
p accounts for every comparison in the experiment (Holm), so an
improvement loop does not get lucky by trying many ideas.

- `ACCEPT`: the improvement interval clears the minimum effect. Keep it; it
  becomes the best, and the next idea is compared against it.
- `REJECT`: worse, no practical effect, a guardrail regressed, or the
  candidate violates the specification. Revert, or fix correctness first.
- `INCONCLUSIVE` turns into more trials up to `--max-trials`, then `REJECT`.
- `INVALID`: trials ran on different machines; rerun on one machine.
- Failed comparison: a trial or the setup crashed, the baseline violates the
  specification, a trial left a process running (it would slow the other
  arm), or the two arms printed the metric a different number of times per
  trial (forged or changed output); `prova exp log <name>` prints what failed
  (`--tail 40` for the end of each log).
- An ACCEPT of 1000x or more carries a warning: check for caching across
  iterations or a smaller workload before believing it.
- Only a win over the current best changes the best: an ACCEPT `--against
  baseline` says the best stays.
- An ACCEPT found wrong afterwards: `prova exp best <name> baseline --reason
  "..."` sets the best back (recorded in the decision log), so later
  candidates are not compared against it.

A foreground `exp run` (and `exp revalidate`) waits at most 9 minutes, or
`--max-wait <duration>` when your tool calls are shorter; continue with
`prova exp wait <name> --max-wait 1h` (any length: the 9 minutes are only
the foreground budget). To wait for a long comparison, run that one command,
in the background if your tool calls are short, never a shell loop around
`exp status`. An oracle that cannot run (exit 126 or 127: command not found)
fails the comparison with a reason saying so; it is never a REJECT, so install
what it needs and run again. `prova exp status` opens with the verdict
(experiment, ACCEPT or REJECT or the state, candidate against reference,
comparison id, trials) and ends with `next:`; it exits 0 when a kept best
stands after a later REJECT. The Holm family is every hypothesis tested in this experiment on its metric;
a revalidation replicates one, adds none, and a revalidation that does not
hold, or is void (extra metric lines, leaked processes, rewritten tracked
files), withdraws the accept (the best goes back). A comparison that
measured nothing (setup or oracle could not run, a crash) leaves the best as
it was. `caveat:` lines in the verdict flag a weak protocol, other
experiments on the same baseline, or a protocol with no `--oracle` or
`--spec` (correctness unchecked: only speed was judged).

Two caveats are about the machine, not the code. Read them before you
report the verdict:

- `the baseline's wall_ms here is median 1.2 s (MAD 30 ms); on the same
  baseline commit in comparison 3a9c.. it was median 100 ms (MAD 2 ms): ...`
  The baseline arm itself measured differently from earlier comparisons of
  the same commit and metric: its median moved by more than the minimum
  effect, or its spread (MAD) changed five-fold. The machine was busier or
  noisier than before, and an ACCEPT or REJECT may be about that. Run
  `prova exp revalidate <name>`, on a quieter machine if you can, and report
  the revalidated verdict, not this one.
- `the candidate arm's wall_ms varied 40x as much as the other's`: with no
  earlier comparison to set it against, one arm's spread is far above the
  other's. The same advice: revalidate before reporting.
- `1 trial(s) waited on a file lock held by another process (4.262 s in
  all): the wait is left out of their wall_ms and of the time limit`:
  a trial blocked on a lock another process held (a shared machine lock).
  Its `wall_ms` leaves the wait out (found by looking every 0.1 s, so each
  end of the wait is off by up to that) and it is not killed for it, bounded
  by four times `--kill-after`. `prova exp log <name> <trial>` says how long
  it waited and on whom. Nothing to do unless the numbers look off; then
  revalidate.

```
caveat: 1 trial(s) waited on a file lock held by another process (4.262 s in all): the wait is left out of their wall_ms and of the time limit; it was found by looking every 0.1 s, so each end of a wait is off by up to that; `prova exp log e 1` shows the first
```

prova guards the verdict against honest mistakes (what it checks:
[references/integrity.md](references/integrity.md)). It does not sandbox the
arms or hide the session's environment from them, and it cannot judge code
written to fool the measurement, or to detect the oracle or the benchmark:
read the candidate's diff before reporting a win, large or not.

## Reading the evidence

Everything about an experiment is readable through prova, in the views
below. Read them whole: never query `prova.db`, filter the text with
`grep` or `sed`, or write scripts over the JSON. A view you need is
missing? Say so (a prova bug) rather than script around it.

```sh
prova exp status <name>                 verdict first, then why, every metric, the decisions, next: last
prova exp status <a> <b> <c>            several: a short block each (verdict, reason, primary metric, next:); the worst exit code
prova exp status <name> --verbose       also the hypothesis and the protocol (always in --json)
prova exp trials <name> --since <seq>   trials after <seq> of the latest comparison (numbers restart per comparison; --comparison <id> pins one)
prova exp list [PATTERN]                newest first, one line each: best, latest verdict or state, primary median change
prova exp list --running --since 2h     only those running now, or made in the last 2 hours
prova exp wait <name> --max-wait 1h     wait; while running it prints only the state and next:
prova exp log <name> [<trial>|oracle-candidate] [--comparison <id>]   kept logs of what failed
prova exp status <name> --comparison <id>    an older comparison (ids are in the decisions)
```

A dashboard of experiments takes one call, never a loop or a `grep`:

```
$ prova exp status speed p95
experiment speed  ACCEPT  c1 vs baseline  (6 + 6 trials, target 6 per arm, max 10, took 3.0s)  comparison c2eed346  best=c1
reason: wall_ms improved: estimate -82.6%, median 303.4 ms -> 52.86 ms (5.74x better) (CI [-82.6%, -82.5%], lower is better, p=0.0022; 0.0022 is the smallest p possible with 6 + 6 trials)
  wall_ms: 303.4 ms -> 52.86 ms (-82.6%), p=0.0022
next: it is the best now, but only its speed was checked: run the tests (or add an --oracle); ...

experiment p95  no comparison yet  best=baseline
next: prova exp candidate p95
```

A short block keeps what a plain ACCEPT or REJECT would hide: every
`caveat:` line, and the row of a guardrail that rejected or that did not
show it held, so a verdict is never read without its warnings:

```
$ prova exp status speed p95
experiment speed  ACCEPT  c1 vs baseline  (5 + 5 trials, target 5 per arm, max 10, took 2.8s)  comparison 1ec5c319  best=c1
reason: wall_ms improved: estimate -79.3%, median 313.0 ms -> 64.89 ms (4.82x better) (CI [-80.1%, -78.8%], lower is better, p=0.0079; 0.0079 is the smallest p possible with 5 + 5 trials)
  wall_ms: 313.0 ms -> 64.89 ms (-79.3%), p=0.0079
  mem_kb: 100 -> 100 (+0.0%), p=0.4444
caveat: no oracle or spec in the protocol: correctness was not checked, only speed
caveat: guardrail mem_kb did not show it held: its change may be as bad as +100.0% (interval [+0.0%, +100.0%]); more trials narrow it
next: it is the best now, but only its speed was checked: run the tests (or add an --oracle); ...
```

A name that is not an experiment exits 2 with every missing name said
(and, for a comparison id, `prova exp status <its experiment> --comparison
<id>`). A guardrail cannot be the primary metric. `exp show` and `exp
compare` are not commands: `exp status` is.

Finding your own experiments among many is `exp list` with a pattern (a
case-insensitive part of the name); the hypothesis is shortened to one line
there, whole in `--json`:

```
$ prova exp list SPE
speed  best=c1  ACCEPT c1 vs baseline (6 + 6 trials), wall_ms median change -82.6%  (1 decision)  a cached lookup beats the linear scan, because the scan dom…
```

`exp status` has a table of every metric the workload printed: its role
(primary, guardrail, secondary), n per arm, both medians, and the change of
medians. Warmups and failed trials are left out and counted. Running,
cancelled and failed comparisons show the same table, labelled
descriptive: p and the interval come only with the verdict, so no one
stops early on a lucky p. A decided comparison adds the test of each
metric: its estimated change and interval (the verdict's numbers, which
can differ from the change of the medians when trials spread), a
better/worse word only when the test is not noise, and p. Secondary
metrics get a raw p, marked "not in the verdict".

For fields, `--json` on `exp status`, `exp wait`, `exp trials` and `exp
list`. `exp status --json` is `prova.exp-status.v1` (schema
`schemas/exp-status.v1.json`):

- `comparison.metrics[]`: `metric`, `unit`, `role`, `n_baseline`,
  `n_candidate`, `baseline_median`, `candidate_median`, `*_mad`, `change` (of
  the medians), and `test` (`p`, `p_adjusted`, `estimate`, `change_ci`,
  `in_verdict`), which is null
  until decided;
- `comparison.left_out`: `warmup`, `failed`;
- `comparison.result`: the verdict's own statistics;
- `decisions[]`: `comparison`, `candidate`, `decision`, `reason`.

`exp trials --json` gives trials as `exp export` has them: `seq`, `arm`,
`warmup`, `state`, `exit_code`, `samples[]` with `metric`, `value` and
`unit`.

`prova exp export <name> [--comparison <id>] [--output FILE]` prints
`prova.exp-export.v1` (schema `schemas/exp-export.v1.json`). It holds the
frozen protocol, each comparison with its full verdict, every trial with
its samples, and the decisions and best resets. It is the evidence to
attach to a report, not a view to script over. It only reads, so it is
safe while a comparison runs, and says `"partial": true` then.
`prova exp protocol` is not a read: it changes the protocol and is refused
after the first trial. A new `--metric` needs its own `--better`.

Before reporting: `prova exp revalidate <name>` runs the best against the
original baseline with fresh trials. `prova exp status <name>` shows the
decision log. Report the experiment name, the verdict line and the interval;
"it looked faster" is not a result.

## 5. Experiments under a specification

When correctness can be stated, it is stated before the experiment (skill
`prova-spec`), and the experiment only compares correct implementations:

```sh
prova exp new route --hypothesis "A* expands fewer nodes than BFS, same paths" \
  --spec spec/shortest.qnt --oracle "make conformance" \
  --metric nodes_expanded --better lower --min-effect 20% --trials 5 -- ./bench-route.sh
```

- The specification files are frozen by content hash in the protocol. A candidate
  that edits them is a violation. Freeze the oracle's own files too (its
  conformance test, its reference table, the Makefile target): pass each
  with `--spec`, or a candidate could weaken the check instead of the code.
  `exp new` warns about files the oracle names that are not frozen;
  `prova exp protocol <name> --no-spec <file>` (before the first trial)
  unfreezes one added by mistake.
- `prova exp protocol <name> --spec <file>` (before the first trial) changes
  only what it names and prints the resulting protocol; `prova exp status`
  shows it too.
- The oracle runs once per arm before any trial. A violating candidate is
  rejected without being measured; a violating baseline fails the
  comparison. So does a baseline oracle that exits 0 but shows no test:
  run it verbosely (`go test -v`, `pytest -v`) or have it print a TAP line
  per check (`ok 1 - name`).
- Accuracy works the same way: `--spec data/eval.csv` freezes the dataset,
  the workload prints `{"metric": "accuracy", ...}`, `--better higher`.

## Patterns

- Improvement loop: one idea per candidate, each against the current best;
  `prova exp status` keeps the keep/discard log.
- Prepared alternatives (as in prova's own fixtures): keep each variant as a
  patch or file, apply, `prova exp candidate --label`, run, revert.
- Noisy machine: more trials does not fix a busy machine. Close the noise
  source, or use a deterministic metric (allocations, instructions, steps).
