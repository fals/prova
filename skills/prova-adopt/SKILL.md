---
name: prova-adopt
description: Puts an existing project's tests under prova without changing how the project runs them. Use when a repository has no prova.toml yet, when `prova run` reports level opaque, or when asked to set up prova, adopt prova, or make tests run through prova.
---

# Adopt prova in an existing project

prova wraps the test command the project already has. Never edit the
project's test scripts, Makefile or CI config to adopt prova.

## Steps

1. Run the existing command through prova and note the level it reaches:

   ```sh
   prova run -- make test          # or ./scripts/test.sh, npm test, ...
   ```

   The summary line says `level opaque | result files | recognized output | native stream`.

2. Let prova propose a `prova.toml`:

   ```sh
   prova adopt                     # prints a proposal, writes nothing
   prova adopt --write             # writes prova.toml if none exists
   ```

   Read the proposal. `run` is the project's own command. `select` is the
   framework command that runs only tests matching `{filter}`. prova passes
   the filter as one shell word: never put `{filter}` inside quotes of your
   own, with one exception: a wrapper that runs `sh -c "$*"` (`./dev`) takes
   the whole command as one quoted argument, and then `{filter}` goes inside
   that argument: `./dev "dotnet test --filter FullyQualifiedName~{filter}"`.
   There prova hands the filter to the inner shell as one single-quoted
   word, so spaces and `$` (`CalcTest$Division`) survive; write no quotes
   around `{filter}` there.
   `prova adopt` keeps such a wrapper and its quoting from your earlier runs
   (the one most runs used).

3. Verify selection with one real test name taken from step 1 output:

   ```sh
   prova adopt --verify default --filter <test name>
   ```

   Passed means only matching tests ran. If it fails, fix `select` in
   `prova.toml` and verify again. Without a working `select`, every fix
   iteration reruns the whole suite.

4. If step 1 stayed at level opaque, prova sees only pass/fail of the whole
   run. First try an injection recipe: it raises the level through the
   environment, with no edit to the project. Add it to the suite in
   `prova.toml` (`inject = ["pytest-reportlog"]`) or try it once with
   `prova run --inject <recipe> -- <command>`:

   - `pytest-reportlog`: every pytest test live (needs the pytest-reportlog plugin);
   - `pytest-junit`: pytest writes a JUnit report prova reads;
   - `vitest-stream`: prova's Vitest reporter; also add
     `--reporter=default --reporter="$PROVA_VITEST_REPORTER"` to the suite command;
   - `go-nocache`: `go test` reruns tests instead of replaying cached results.
   - `gotestsum-json`: a command that runs gotestsum writes Go's own event
     stream (`GOTESTSUM_JSONFILE`), read live: every test, with packages
     (gotestsum's default output shows only failures).

   Only if no recipe fits, propose to the user (do not apply silently) one
   change that raises the level, as a separate commit they can refuse, for
   example enabling the framework's JUnit XML reporter or verbose output.
   See the `prova-<language>` skill for the exact flag.

   When no recipe fits and the command is not a test framework at all (a
   QEMU boot, a smoke script, a build that prints its own verdict), make
   its exit code say the verdict; see the next step.

5. The exit code is the verdict (ADR 0041): a run passes when the command
   exits 0 and fails on any other exit, and nothing prova reads in the
   output changes that. So the whole chain from `prova.toml` to the runner
   must keep the runner's exit. `prova adopt` walks it (the Makefile
   recipe, the npm scripts, and the scripts and targets they call) and
   names every line that throws the exit away:

   - a pipe without `pipefail` (`go test ./... | tee out.txt`: the exit is
     `tee`'s);
   - `|| true`, `|| :`, `|| exit 0`, `; exit 0`;
   - a make recipe line that starts with `-`, `make -k`, `make -i`, and
     `.IGNORE`;
   - not read: shell control flow (`if`, `case`, functions), which cannot be
     checked exhaustively; read the script yourself.

   Real output, for a Makefile `test:` recipe of `go test ./... | tee test.out`:

   ```
   # note: `make test` swallows the exit code of the tests: a pipe without `pipefail` (the exit is the last command's, not the runner's) in Makefile `test`: `go test ./... | tee test.out`. prova takes the exit code as the verdict, so this can hide a failing exit
   # note: suite `default` calls the runner directly and keeps its exit code; suite `make` (or the project's own command) swallows it, so a failure there passes
   ```

   When no suite already calls the runner directly, adopt proposes one
   named `direct` (the line without the pipe, the `-`, the `|| true`):
   run that suite, or fix the line. This is a suggestion only: never edit
   the user's Makefile or scripts to do it, and say which line it is.

   prova runs a suite's own command string with `pipefail` (`bash -o
   pipefail -c`, or `sh` with `set -o pipefail` when that shell takes it),
   so a pipe written in `prova.toml` is honest; a pipe inside a script or
   a recipe is not reached, which is why adopt looks there. Without bash
   or a pipefail shell the run says `pipes in this command can hide a
   failing exit: install bash or remove the pipe`.

   A script that prints its own verdict (a QEMU boot, a smoke script) and
   exits 0 after a failed step: make the suite command check the line, so
   the exit says it:

   ```toml
   [suite.boot-qwen]
   run = "scripts/boot-qwen.sh | grep -q '^boot-qwen: ok$'"
   ```

   `grep -q` exits 1 when no line matches, and `pipefail` keeps a failing
   script's own exit. Old `pass = ` and `fail = ` keys are gone: a
   `prova.toml` that still has them is a usage error (exit 2) that names
   the key. Pick a line only a success prints: any line from any process
   counts (a debug `echo`, `set -x`).

   What prova does read in the output is detail and notes: per-test
   results, the first failure live, `note:` lines such as `no test was
   seen` or `failures were reported while the command exited 0` (with the
   likely cause: a pipe without pipefail, `|| true`, make's `-`). A note
   never changes the verdict; act on it by fixing the chain above. Do not
   declare anything for a suite prova already sees at a higher level.

6. `.prova/` must be in `.gitignore`: `prova init` (the command that
   installs these skills) adds it; otherwise add the line. `prova.toml`
   belongs in version control; commit it when the user's workflow allows.

Then use the `prova-test` skill for the fix loop.

If the project's tests run through a wrapper (`./dev make test`,
`docker compose run app pytest`), run it once with `prova run -- <wrapper
command>` before `prova adopt`: the proposal keeps that wrapper in `run` and
`select`. `prova adopt --verify` says first why a command could not run
(exit 127, `No module named pytest`) and gives the filter syntax of the
framework it found. When a selection ran 0 tests it says the filter did
not reach the framework or matched nothing, and shows the output to read.
Surefire and VSTest select by method: a parameterized case runs with its
siblings.
