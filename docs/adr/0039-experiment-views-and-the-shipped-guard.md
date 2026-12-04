# 0039: Experiment views agents read whole, and a guard shipped with the binary

Status: Accepted (2026-12-04). Amends [0019](0019-one-command-per-intent.md) (what the experiment commands show) and [0037](0037-prova-keeps-what-it-can-know.md) §6 (`exp export` is evidence to attach, not the view to read).

## Context

Issue #147 comes from one session (prova 0.3.4): about 12 experiments, some
of them multi-hour with 15 to 20 metrics per trial. The agent wrote more than
30 one-off scripts over `exp export` and `exp status --json`, guessing field
names and filtering warmups differently each time. It also piped `exp status`
and `exp wait` through `grep` and `sed` more than 60 times. The text did not
hold the views it needed:

- only the primary metric had statistics in the text;
- there was no per-trial view while a comparison ran;
- `exp list` showed no verdicts;
- every poll printed the whole report.

Its project had no hook: the guard against filtering prova output existed
only in this repository (`.claude/hooks/require-prova.sh`).

## Decision

1. **`exp status` shows every metric.** A table gives each metric of the
   shown comparison its role (primary, guardrail, secondary), n per arm,
   median and MAD per arm, and the relative change of medians. Warmup and
   failed trials are left out and counted. This works for running,
   cancelled and failed comparisons as well.
2. **No test before the decision.** p and the confidence interval are shown
   only for a decided comparison. Until then the numbers are labelled
   descriptive. Reading a p mid-run and stopping on a lucky one is the
   optional stopping the frozen protocol prevents ([0007](0007-experiments.md)).
   In a decided comparison the primary and guardrail rows are the stored
   verdict's. Secondary metrics get a raw p computed on read, marked as not
   part of the verdict and not adjusted.
3. **Status JSON is a contract.** `exp status --json` (and `exp wait
   --json`) carry `schema: prova.exp-status.v1`, with its schema in
   `schemas/exp-status.v1.json`. The fields that existed before stay.
4. **`exp trials`** prints one row per trial (arm, warmup, state, exit,
   duration, chosen metrics). `--since N` gives incremental polling, and
   `--json` gives the trials in the `exp export` shape.
5. **`exp list`** gives each experiment's latest comparison (state or
   verdict, trials, change of the primary median) and has `--json`, with
   its schema in `schemas/exp-list.v1.json`.
6. **`exp wait` is short while the comparison runs.** It prints the state,
   the trial progress and `next:`. The full report comes when the comparison
   ends.
7. **The guard ships with the binary.** `prova guard` reads a Claude Code
   PreToolUse hook's JSON and blocks three things:
   - prova output piped into another command (also through `bash -lc`,
     `eval`, compound commands, `$(...)` or `<(...)` that feed another
     command, wrappers such as `xargs` and `npx`, and a script fed to a
     shell on stdin);
   - direct reads of prova's store (`prova.db`, `catalog.db`);
   - a `prova.toml` suite command run without prova, in any spelling of
     the same command (`python3 -m pytest`, `make -C . test`,
     `bash scripts/test.sh`). Listing and help flags (`--list`,
     `--collect-only`, `--version`, `--help`) run no tests and pass, and
     a `cd` out of the project root takes what follows out of the rule.

   The guard reads the shape of a command, not its data flow: it does not
   follow two-step flows (`prova status > f; grep f`, `x=$(prova status)`
   then `echo "$x" | grep`) or globbed and computed paths. It stops the
   careless filter, not a determined one.

   Each block names the prova command that gives the answer. `prova init`
   merges the hook into `.claude/settings.json`. It keeps every other
   setting and leaves a file it cannot parse untouched.

## Consequences

- An agent gets every number #147 rebuilt by hand from one command whose
  output it reads whole.
- `exp export` stays complete evidence to attach to a report. Skills say
  not to script over it.
- Harnesses other than Claude Code get the rules only from the skills and
  the AGENTS.md section. Their hook formats differ; a guard for each is
  added when asked for.
