# 0040: Output an agent reads whole

Status: Accepted (2026-12-11). Amends [0004](0004-liveness-and-fail-fast.md) (a run blocked on a lock is waiting, not stalled), [0014](0014-central-store-and-server.md) and [0017](0017-no-false-passes.md) (which pass is "the last passing run"; a declared pattern as evidence), [0019](0019-one-command-per-intent.md) (several suites in one intent), [0020](0020-oracle-evidence-and-stalls.md) §3 (a lock wait does not end a wait) and [0039](0039-experiment-views-and-the-shipped-guard.md) (the order of `exp status`, several experiments at once).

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
   stderr, and the run's own output comes before the block only when the
   run did not pass. `prova run --detach` still prints the id alone,
   `prova exp run --detach` prints its `comparison <id> started` line first
   and `next:` last (a warning may sit between them), and `--json` one
   object (0019 §4).
2. **A run blocked on a lock is waiting, not stalled.** A run waits while
   one of its processes is blocked on a file lock held by a process that
   is not one of its own. Its own processes are the run's observed process
   tree, leaked children included (0004 §6). prova reads this from
   `/proc/locks` each time it checks liveness:
   - a blocked waiter is a `->` line under the holder's entry, which
     covers `flock`, POSIX `fcntl` and OFD locks;
   - a holder shown as pid `-1` (an OFD lock), as `0` (another pid
     namespace, such as a container or the host), or as a pid that no
     longer exists is an unknown holder: the run waits, and the status
     does not name a pid;
   - a holder that is one of the run's own processes does not make the run
     wait, so a run deadlocked on itself still stalls.

   While a run waits, its stall and kill clocks are paused, and its status
   reads `waiting: lock held by pid N (<command>)`. `--until done` goes on
   waiting, within `--max-wait`. A lock wait has its own ceiling,
   `lock_wait_max`, which defaults to four times `kill_after`. When it runs
   out, the run is killed and ends errored, with the reason `lock held by
   pid N`, so every run stays bounded (0004 §5). Locks taken by polling
   (`flock -n` in a loop, a `mkdir` lock, SQLite busy retries) are not
   seen and still read as stalls; docs/scope.md says so.

   The lock is the one the user's script already takes, so nothing is
   declared and no script changes. Any other stall still ends every wait
   (0020 §3). It exits 3, the headline reads `STALLED (still running, no
   verdict)` with the run id, and `next:` is the wait command. Outside
   Linux there is no `/proc/locks`, so a lock wait is a stall there. A
   trial's `wall_ms` and kill limit leave out the time it waited on a
   lock, and the experiment says when a trial waited.

   This changes the lifecycle and a public contract. Before the code
   changes, `spec/run.qnt` and `spec/experiment.qnt` model `waiting`, the
   paused clocks and the lock-wait ceiling (ground rule 2). `event.v1`
   gains `run_waiting` and `run_resumed`, and `--json` carries a `waiting`
   object (`holder_pid`, `holder_command`, `waited_ms`) while a run waits,
   not a new `status` value: the stored status stays `running`. A run is
   looked at for a lock wait at each 0.5 s sample (one read of
   `/proc/locks`, the tree listed only when some waiter exists), and every
   0.1 s while it waits; `run_waiting` is emitted
   when the wait starts and when its holder changes, at most every 5 s, and
   `waited_ms` counts from the start of the wait.
3. **Several suites are one intent.** `prova run A B C [--until …]`:
   - records a batch (one id, its suites, their run ids) and runs the
     suites one after another;
   - prints one line per suite (verdict, counts, run id), and the full
     block only for each suite that did not pass;
   - exits with the worst code of the suites, most severe first: 4, 3, 1,
     5, 0.

   - A suite that fails, stalls or errors (exit 4) ends the batch's wait
     under `--until first-failure`. Under `--until done`, a failure moves
     on to the next suite, while a stall or an error ends the wait.
   - When the wait ends, the suites not yet run are named, and a suite
     still running keeps going detached; its headline says so.
   - The budget is per mode, as in 0019 §2, and the batch shares it.
   - When the wait ends early, `next: prova wait <batch>` continues the
     batch in its own `--until` mode: it waits for the running suite,
     then runs the rest. That is one command, as 0019 asks.
   - Batches are kept in their own table, added by a migration, and
     their ids (`b-` and hex) cannot be mistaken for run ids.
4. **Runs are seen from the worktree they ran in.** The scope of a run is
   `realpath(git rev-parse --show-toplevel)` of its cwd. Outside git, it
   is the realpath of the cwd. `prova status` and the choice of a suite's
   last passing run (0017's "tests that did not run" and missing-test
   checks) use the current scope. When there is no pass in scope, the last
   passing run is the newest pass whose commit is an ancestor of `HEAD`.
   When there is none, nothing is compared, and the output says so. History
   per test stays shared by every worktree (0014). `--repo` widens
   `status` to the whole repository.
5. **An opaque suite can declare its verdict.** A suite in `prova.toml`
   may set `pass = "<regex>"`, `fail = "<regex>"`, or both. The patterns
   are Rust `regex`. They are matched line by line against the run's whole
   stdout and stderr, not the kept excerpt, with ANSI codes removed.
   - A `fail` match fails the run. It wins over a `pass` match.
   - With `pass` declared, exit 0 and no match, the run fails ("pass
     pattern not seen", exit 1).
   - A non-zero exit still fails the run.
   - With tests recognised, the patterns apply as well, and 0017's
     contradictions still fail the run.
   - A `pass` match is evidence (0017): the run counts as verified when
     nothing else says otherwise. The matched line is quoted in the block
     and stored with the run.

   Without patterns, a run that saw no test says in its headline that the
   verdict comes from the exit code only. `decide` in `spec/run.qnt` gains
   the declared patterns, and `passIsEarned` covers them, before the code
   changes.
6. **A guessed command gets the real one.** An unknown subcommand that
   other tools use exits 2 with the prova command for that intent:
   - `show`, `runs` and `report` → `prova status`;
   - `list` → `prova status` (runs) or `prova exp list`;
   - `log` → `prova output` (or `prova exp log`);
   - `compare` → `prova diff`.

   An extra argument to `exp candidate` (`exp candidate E HEAD`) exits 2
   and says that a candidate is the working tree, and how to measure a
   commit. These are not aliases, so each intent keeps one command (0019).
7. **Experiments read like runs.**
   - `exp status` opens with the verdict. Hypothesis and protocol come
     with `--verbose` and stay in `--json`.
   - `exp status A B C` prints one short block per experiment and exits
     with the worst code.
   - `exp list [PATTERN] [--running] [--since D]` lists the newest first,
     one line per experiment, with the hypothesis shortened. `PATTERN` is
     a case-insensitive substring of the name.
   - `exp candidate` and `exp run --detach` end with `next:`, except as
     §1 exempts.
8. **A noisy baseline is said.** A decided comparison carries a caveat in
   either of two cases, and the caveat gives the numbers and suggests
   `prova exp revalidate`:
   - its baseline arm's median or MAD differs from earlier comparisons of
     the same baseline commit and metric: the median by more than the
     minimum effect, or the MAD five-fold;
   - the comparison has no such history, and one arm's MAD is more than
     five times the other's.
9. **Every change is taught where agents read.** Each behaviour above
   ships in the same PR with:
   - the skill text that tells an agent when to use it;
   - a worked example in the skill, showing the command and the output an
     agent sees;
   - the `--help` example, and the guard message where one applies (the
     guard names `prova run a b c` in place of a loop with a pipe).

   A change is done when a cold agent, with only the skills, uses it
   without filtering prova's output. The release's acceptance round checks
   this.

## Consequences

- An agent gets what it filtered for from one command, read whole.
- The guard (0039 §7) keeps blocking filters, and its messages name the
  forms above: `prova run a b c` in place of a loop with a pipe.
- A suite that waits on a machine lock held by another agent no longer
  reads as stalled, so the agent stops grepping ids and waiting again; a
  real hang still returns within the stall budget.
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
- **`--until done` waiting through every stall.** This was the owner's
  first choice. The review showed that it also waits out a real hang, for
  up to 9 minutes a call, which is what 0020 §3 ended. The stalls in #163
  were lock waits, so §2 tells those apart instead.
- **A lock that prova takes, declared in `prova.toml`.** The scripts in
  #163 already take the lock, and one held by prova as well would make them
  wait for prova forever. Detecting the scripts' own lock needs no change
  to them (0013).
