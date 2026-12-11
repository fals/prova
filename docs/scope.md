# What prova promises

prova is one binary that runs a project's existing test command for a
coding agent, tells it what happened as soon as it can, and remembers it. It
promises what it can know from the command, its output, its result files and
its process tree. Where it cannot know, it says so and does not guess.

## Promised

**The test loop**, for any command (`prova run -- <cmd>`) or a suite in
`prova.toml`:

- the run's outcome and exit code (0 passed, 1 test failure, 2 usage,
  3 stall/killed, 4 infrastructure, 5 still running), never green when
  the command or a test failed;
- the first failure while the suite still runs, slow and stalled tests, all
  within a bounded wait that ends with the one command to run next;
- rerunning one test (`--select`), repeating a run (`--repeat`), cancelling
  it (the whole process group);
- per-test history **within a suite** (an ad hoc command is its own suite):
  first time seen, new failure, failed before, last passed, flaky (passed and
  failed on the same code in the same suite), failing now;
- quarantine that names known flaky tests in the open and never makes a run
  pass;
- test sizes from what tests used, slowest tests, diffs between runs;
- a suite declaring its own verdict for a command that prints one (`pass` and
  `fail` patterns in `prova.toml`, matched on the run's whole output), and
  saying in the headline when a run's verdict rests on the exit code only;
- `prova adopt` proposing a `prova.toml` and verifying single-test selection.

**Fidelity** rises with what the tools print: opaque process, result files
(JUnit), recognised output, native streams (nextest, `go test -json`, the
Vitest reporter, pytest-reportlog).

**Experiments** (`prova exp`): a frozen protocol, interleaved trials,
Mann-Whitney with an effect interval and Holm correction, verdicts, an
oracle or specification check that rejects a candidate that breaks the
behaviour, revalidation of the best, every metric's medians and change in `prova exp
status` (tested only once decided), per-trial rows (`prova exp trials`), and
the raw evidence behind every verdict (`prova exp export`).

**Guard** (`prova guard`, installed by `prova init` for Claude Code): blocks
prova's output piped into other commands or sent to a file or `/dev/null`
(`prova ... > file`, `>/dev/null 2>&1`; `2>&1` is allowed, and so are
`prova completions > file` and `prova --help > file`), reads of `prova.db`,
and a `prova.toml` suite's command run without prova (`bash -n script`, which
only parses, is not a run).

## Not promised

- **Containers prova was not told about.** A cancel stops a container only
  when the command names it (`--name`, `--cidfile`). Otherwise prova says
  the container may still run and how to stop it.
- **Test places prova cannot read.** A test's place is what its runner
  prints (Vitest root, pytest rootdir, cargo and nextest binaries, Go
  package), relative to the repository. prova does not infer it from panic
  paths, container mounts or a search of the disk; an unknown place is shown
  as unknown and never shares the history of a test whose place is known.
  Several results of one name with no place printed (quiet `cargo test`,
  pytest without its header) are one failed result for that run, with no
  history, and the run says so.
- **History across suites.** Each suite and each ad hoc command keeps its
  own history; the same test run another way starts its own.
- **Deliberately adversarial experiment candidates.** prova keeps a
  candidate from changing the harness (tests, benchmarks, build files,
  expected data), checks the oracle, reports leaked processes and tracked
  files a trial rewrote, and flags implausible wins. Every trial of both
  arms must report the primary metric and each guardrail as often as the
  others, in one unit, or the comparison is void; an accept whose trials
  took surely longer by prova's own clock carries a caveat. It does not
  sandbox arms, hide secrets from them, or detect every candidate written
  to fool the measurement (a candidate's code can print, or hide, lines of
  the benchmark's own output); review the candidate's diff.
- **Code inside the user's tests.** prova never injects code into test
  processes. Opt-in recipes (`--inject`) only set the runner's own
  options and reporters. So a stream is as prompt as its runner: Vitest's
  reporter hears of a start or an early failure at Vitest's own reporting
  cadence, which can be a few seconds late.

## Known limits

What follows from the rules above, so it is not a surprise:

- **A result file is attributed to the run by when it changed, not by who
  wrote it.** After the run, prova reads the JUnit and TRX files under the
  workspace root that are new or changed since the run started. A suite in
  a batch finds them as a lone run does. Another checkout of the repository
  (a linked git worktree, such as an agent's under `.claude/worktrees/`) is
  not searched: its files change when its owner works. Any other process
  that writes a result file in the tree during the run, including a
  background process an earlier suite left behind, is counted as this
  run's; `results` globs add places, and prova does not tell the writers
  apart.

- **A declared `pass` or `fail` pattern matches any line any process
  prints**: a debug `echo`, `set -x` output, a `cat` of expected output. A
  line split across stdout and stderr is not joined, and a `\r`-redrawn
  line is matched by segment. A `pass` must start with `^` (refused at load otherwise); a `fail`
  may match anywhere. Choose a line only a
  success (or a failure) prints; prova refuses a pattern that matches an
  empty line, and a `pass` that a generic line (`x`, `ok`, `a b`) matches (`.`, `\w`). `pass` is matched on what a terminal shows (the last `\r` segment); `fail` on every segment. A pass match does not verify a selection (`--select`) in which
  no test was observed.

- **A lock wait is seen only where the kernel lists it.** A run blocked on a
  file lock held by a process outside the run reads `waiting: lock held by
  pid N`, with its stall and kill clocks paused, bounded by `lock_wait_max`
  (four times `kill_after`; ADR 0040 section 2). prova reads `/proc/locks`,
  so this is Linux only: elsewhere a lock wait is a stall. It sees `flock`,
  POSIX (`fcntl`) and OFD locks; a lock taken by polling (`flock -n` in a
  loop, a `mkdir` lock, a SQLite busy retry) is not a blocked waiter and
  reads as a stall. A waiter holding an OFD lock request is not matched to
  the run (the kernel lists no pid for it), so it stalls. A holder in
  another pid namespace (a container, the host), an OFD lock holder, or a
  holder that has exited is an unknown holder: the run waits and no pid is
  named. A holder inside the run's own tree is a deadlock, and stalls. The
  poll is every 0.5 s (and every 0.1 s once the run waits), so a `stall_after` under about a second can fire before the
  first look. An experiment trial leaves the time it spent blocked on a lock
  out of its `wall_ms` and its kill limit, looking every 0.1 s, so each end of
  a wait is off by up to that; the comparison says a trial waited, and the
  trial's log (`prova exp log <exp> <trial>`) says for how long and on whom.
  A wait ends a trial by `lock_wait_max` too: four times its `--kill-after`.
- **`lock_wait_max` is long by default**: four times `kill_after`, which is
  4 hours with its default of 1 hour. One helper of a run blocked on a lock
  hides a stall of the rest of the run for that long (the run is waiting as
  long as any of its processes is blocked on a foreign lock); set `kill_after`
  or `lock_wait_max` in the suite for a shorter bound. A run deadlocked on
  itself through a holder that has exited while a child it started still
  holds the lock reads as an unknown holder and waits until that ceiling.
- **A noisy baseline is said, not corrected.** A decided comparison carries
  a caveat when its baseline arm's median or spread differs from earlier
  comparisons of the same baseline commit and metric, or, with none, when one
  arm's spread is five times the other's (ADR 0040 section 8). The spread is
  floored at 0.5% of the median, so a metric that does not vary is not
  "noisier" by a rounding digit. It says the numbers; the verdict stands, and
  `prova exp revalidate` measures again.
- **A known flaky test makes every pass of its suite carry a warning**, and
  `last green` stays at the last pass without one. The exit is unchanged
  (ADR 0041). A quarantine names the test in every run but does not change
  this. Fix or remove the flaky test, or rerun the rest with `--select`.
- **pipefail covers a suite's own command string only** (ADR 0041). An argv
  command (`prova run -- sh -c 'a | b'`) is run as given, without a shell
  of prova's, and a pipe inside a script or a Makefile recipe is the
  script's own: prova cannot reach it. `prova adopt` names those lines and
  proposes a suite that avoids them; the run notes failures printed under
  exit 0. Without bash or an `sh` that takes `pipefail`, the run says so.
- **A bash that is `sh`** (Arch, Fedora) already behaved as bash. On a host
  whose `sh` is dash, the move to `bash -o pipefail -c` also means
  `BASH_ENV` is sourced, exported functions are inherited, and `echo`
  escapes differ. A suite that needs plain `sh` semantics calls `sh -c`
  itself.
- **Runs recorded before the exit code became the verdict keep the verdict
  stored then.** Some were decided by output, and old Errored signal rows
  show as stored. `prova history` mixes the two contracts for a suite that
  predates it; prova does not rewrite stored runs. Out of scope: a
  migration cannot recover why an old run was decided as it was.
- **Exit 141 stays FAILED.** A reader that closed the pipe early
  (`cargo test | head`) kills the writer; the run notes it and the fix is
  to drop the pipe, since prova keeps the output.
- **Experiment setup and oracle commands run as `sh -c` without pipefail.**
  Their exit decides whether a trial starts or a candidate is rejected; a
  pipe in them hides a failure. Write them without a pipe.
- **The exit code is the verdict, so a swallowed exit is a pass.** A script
  that ends in `exit 0` after a failed step, `|| true`, make's `-` prefix,
  `make -k` passes with a note naming the likely cause. The notes are text: a framework's wording that prova does not
  recognise gives no note, and the pass stands. Out of scope, by design: a
  verdict decided by reading text.
- **Shell control flow is not read.** `if pytest; then ...; fi` may or may
  not swallow the exit (`else exit 1` keeps it), and `case`, functions and
  `trap` are as open. A rule that reads them cannot be made exhaustive, so
  adopt flags only one-line shapes that are unambiguous. A swallowed exit
  behind control flow still passes, with the note about failures printed
  under exit 0.
- **`prova adopt` follows the chain three levels deep** (Makefile targets
  including `$(MAKE) t` and `make -C dir t`, npm scripts, scripts named by
  path or with a shebang; `make -i`, `.IGNORE` (also `.IGNORE: target`), a
  trailing `; true`, `|| echo`). A Makefile whose `SHELL` or `.SHELLFLAGS`
  sets pipefail is not flagged; a runner started by an
  interpreter's own code (`python run_tests.py`, a Gradle task) is not
  opened.
- **The same command run ad hoc and as a suite keeps two histories**
  (`cmd:<hash>` and the suite's name). Use the suite once `prova adopt` has
  written it.
- **A container client hidden inside a script** (`./test.sh` running
  `docker run`) is found in the process tree for liveness, but `prova adopt`
  cannot propose its wrapper and a cancel can stop its container only when
  the script names it.
- **A container is stopped only when its name is known and so is the
  client's connection.** On Linux prova reads the client's own environment
  (`DOCKER_HOST`, `DOCKER_CONTEXT`, ...) and global options (`--context`,
  `-H`) and kills through them. On macOS it stops a container only when the
  run's own command names it; a client found only through `ps` gets the
  "may still run, stop it yourself" warning, since `ps` joins its words. A
  container name in a shell line is read before the shell expands it:
  `--name "$NAME"` is not resolved, and that container is not stopped.
- **What prova sees depends on the runner's verbosity.** Quiet output shows
  failures, not passes; with no place printed, which of two same-named tests
  a result belongs to can depend on what was printed. Verbose output or the
  native stream `prova adopt` proposes avoids both.
- **A selection is checked only when it names a test or its place**: a
  test with its module, file or package (`analysis::tests::x`,
  `tests/test_calc.py::test_ok`, `example.com/m/pkg::TestParse`), a Go
  subtest (`TestTable/x`), a dotted .NET name (`Calc.CalcTests.Adds`), a
  Go package (`example.com/m/pkg`: `go test -run` cannot select a package,
  so every package's tests run), or a pytest file, module or class by its
  path or printed name (`tests/test_calc.py`, `tests.test_calc.TestCalc`,
  or a test written dotted, `tests.test_calc.test_ok`).
  The selected test, or a test in the selected Rust module
  (`analysis::tests`, `analysis::`), pytest or .NET class, Go package or
  pytest file, or Vitest or Jest `describe` block, must have run, not been
  skipped. A pytest file names its tests and the classes in it, known by
  a capital (pytest's `Test*`): a lowercase class is not counted, and in a
  package named like the file, a module whose own name and package names
  are all capitalised (`Integration/TestSvc.py`) is taken for a class. A
  file from `./` is the one at the rootdir. A bare name (`parse`) or any
  other file is only the framework's filter and is not checked. A name
  may leave out the start of its module, package, namespace or path
  (`tests::x`, `test_calc.py::test_ok`,
  `pkg::TestParse`, `calc.test.ts::adds`, `CalcTests.Adds`, `Nested.Adds`
  for a nested class), and then also names a test of that name under a
  longer path. A `describe` block names the tests whose full name starts
  with it and ` > `, as `-t` matches them, so a title holding ` > ` counts
  too; an `it.each` template is selected by its cases' names (`muls 1`),
  not by its own (`muls`). A .NET selection in a run with a TRX file is
  checked against the tests that file lists, by class and method with a
  case's arguments (`Sum(x: 1)`, `Row(1,2)`), whatever name they were
  shown under (a `DisplayName`); an NUnit `TestName` is the method name
  the TRX file gives. A run that has a test named otherwise than a dotted
  name (a generic class or method; a `DisplayName` with no TRX file; an
  NUnit `TestName` such as `Skipped more` or `Go::fast`) is not checked
  against a dotted selection, and neither is a selection written with a
  space before its arguments (`Row (1,2)`). Microsoft.Testing.Platform's
  `--report-trx` file gives a test's shown name as its method, so there a
  `DisplayName` or a data row (`Row (1)`) is named otherwise too. An MSTest data
  row with a `DisplayName` has no arguments in its TRX file: select it by
  its method, since a selection by its arguments fails. Behind a script
  that runs .NET beside another framework, a dotted selection that no
  test of the TRX file has passes when a test with a place or class
  (`calc.CalcTest::adds`, `tests.test_x.TestCls::test_a`, a Go package's
  `calc::TestAdd`) in the selected place ran; a name the TRX file has too
  is the .NET one, so it fails when its .NET tests were all skipped, and
  a name ending like a JavaScript file (`calc.ts`, `Mix.T.js`) is a
  Vitest or Jest file, only that framework's filter and not checked,
  unless the TRX file has it as a test, class or namespace. The runner is
  read from the select
  command (`go test -run`, `pytest`, `-t`, `-Dtest=`,
  `FullyQualifiedName`); behind a wrapper that hides it, a Go package
  whose path reads like a Vitest file under a test-named directory
  (`module TestMod`, package `y.ts`) is taken for that file.
- **Very large outputs take time to record**, in proportion to their
  results (about 15 s for 100,000 passing `go test -v` results, about 1 s
  for 5,000 failing ones; experiments `go-text-ingest` and
  `go-failure-ingest`); prova reports the command's own duration. A long
  history does not add to it: with 1,000 earlier runs in the store, a run of
  1,000 `go test -v` results is recorded in about 1 s (experiment
  `history-scale`).

Decisions behind this page: [ADR 0037](adr/0037-prova-keeps-what-it-can-know.md),
[ADR 0038](adr/0038-same-content-same-code-and-stricter-outcomes.md).
