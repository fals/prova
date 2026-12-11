# 0040: Output an agent reads whole

Status: Accepted (2026-12-11). Amends [0004](0004-liveness-and-fail-fast.md) §2 (what ends a wait for `done`), [0019](0019-one-command-per-intent.md) (several suites in one intent; what `--until done` waits for) and [0039](0039-experiment-views-and-the-shipped-guard.md) (the order of `exp status`, several experiments at once).

## Context

Issue #163 mined 99 Claude Code sessions of one project: 2,918 Bash calls
ran prova, and 2,165 of them (about 3 in 4) piped its output through
`tail`, `grep`, `head`, `sed` or `python`, or sent it to `/dev/null`.
The agents did this even though AGENTS.md and the skills forbid it, and the
agent enforcing the rule did it too. Each filter shows a use for which
prova's output was not enough:

1. Checking several suites took a shell loop with `| grep` per suite.
2. `--until done` returned exit 3 STALLED when a suite waited silently on
   another agent's machine lock. The agent grepped the run id out of
   `next:` and waited again, and once took the stall for the result.
3. Finding the id of the run just started took `prova status | grep`.
   With many worktrees on one `PROVA_HOME`, the newest run was sometimes
   another agent's.
4. An opaque suite printed its own success line, and prova said FAILED or
   "no test result". The agent learned to ignore prova's verdict and
   grepped `prova output` instead.
5. Long or noisy runs were sent to `/dev/null`, to read only the result
   later.
6. `exp status` opened with the hypothesis and the protocol; six
   experiments took six long reports, each cut to the verdict.
7. `exp list` of about 100 experiments was grepped for a prefix.
8. Agents typed commands other tools have (`show`, `runs`, `log`,
   `compare`).
9. "Tests from the last passing run did not run" came from another
   worktree's newer commit.
10. A trial was killed at its time limit while it waited for a machine
    lock.
11. On a shared machine the baseline's spread grew fifty-fold and nothing
    said so.

The rule is not enough: an agent that needs one line from a long output
will cut it. prova has to print the line it needs, and nothing it has to
cut.

## Decision

1. **Every command ends with one final block, read whole.** Its order is
   fixed:
   - a headline with the verdict or state, the run id (or comparison id),
     the suite and the counts;
   - failures, warnings and notes;
   - `next:`, last.

   On a pass the block is all of stdout. Live output and progress go to
   stderr, and the run's own output is shown before the block only when it
   did not pass.
2. **`--until done` ends when the run ends.** A stall or slow test while it
   waits is an event, printed on stderr; the wait goes on. The wait ends
   when the run ends, with its verdict, or when `--max-wait` is used up
   (exit 5 and `next:`, as 0019 §2 says). Exit 3 keeps its meaning for a
   run that ended stalled or killed. `--until stall` and
   `--until first-failure` still return at the first stall, as 0004 §2
   says. A run that never ends is still bounded by `--max-wait` and the
   suite's `kill_after`.
3. **Several suites are one intent.** `prova run A B C [--until …]` runs
   the suites one after another and prints:
   - one line per suite, with its verdict, counts and run id;
   - the full block only for each suite that did not pass.

   The exit code is the worst of the suites', most severe first: 4, 3, 1,
   5, 0. With `--max-wait`, the budget is shared, and the suites not
   reached are named in `next:`.
4. **Runs are seen from the worktree they ran in.** `prova status`, the
   choice of a suite's last passing run, and its "tests that did not run"
   are scoped to the current worktree, the run's `cwd`. The output says so,
   and `--repo` widens the scope to the whole repository. When there is no
   pass from this worktree, prova uses another worktree's and names it.
5. **An opaque suite can declare its verdict.** In `prova.toml`, a suite
   with `pass = "<regex>"` passes only when a line of its output matches.
   A suite with `fail = "<regex>"` fails when a line matches. The matched
   line is quoted, and a non-zero exit still fails the run. Per
   [0017](0017-no-false-passes.md), the match is evidence, recorded with the
   run. Without a pattern, a run that observed no test says in its
   headline that the verdict comes from the exit code only.
6. **A guessed command gets the real one.** An unknown subcommand that
   other tools use exits 2 with the prova command for that intent:
   - `show`, `runs`, `list` and `report` → `prova status`;
   - `log` → `prova output` (or `prova exp log`);
   - `compare` → `prova diff`.

   These are not aliases, so each intent keeps one command (0019).
7. **Experiments read like runs.**
   - `exp status` opens with the verdict. Hypothesis and protocol come
     with `--verbose` and stay in `--json`.
   - `exp status A B C` prints one short block per experiment and exits
     with the worst code.
   - `exp list [PATTERN] [--running] [--since D]` lists the newest first,
     one line per experiment, with the hypothesis shortened.
   - `exp candidate` and `exp run --detach` end with `next:`.
8. **A declared lock is not a stall.** A suite, or an experiment's
   protocol, may declare `lock = "<path>"`. prova takes that file lock
   before it starts the command or the trial, and reports "waiting: lock
   <path>" while it waits. The stall and kill clocks start once the lock
   is held. A script must not take the same lock itself, or it waits for
   prova forever.
9. **A baseline that moved is said.** A decided comparison carries a
   caveat when its baseline arm's median or MAD differs from earlier
   comparisons of the same baseline commit and metric, by more than the
   minimum effect for the median or five-fold for the MAD. The caveat gives
   the numbers and suggests `prova exp revalidate`.

## Consequences

- An agent gets what it filtered for from one command, read whole.
- The guard (0039 §7) keeps blocking filters, and its messages name the
  forms above: `prova run a b c` in place of a loop with a pipe.
- `--until done` can now wait through a stall up to its budget, where it
  used to return after the stall budget. An agent that wants to react to a
  stall asks for it with `--until stall`.
- The share of filtered prova calls in agent transcripts is the measure of
  whether this worked. It is counted before and after the release.

## Alternatives

- **Stronger wording in the skills.** The agents already had the rule and
  broke it about three times in four.
- **Aliases for guessed commands.** These would give two names to one
  intent. Answering with the real command teaches it once.
- **A `[group]` table of suites in `prova.toml`.** This would need config
  for every set; positional suites cover ad hoc sets with nothing to
  declare.
