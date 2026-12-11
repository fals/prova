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
   output changes that. So the whole chain from `prova.toml` down to the
   test runner must keep the runner's exit code. `prova adopt` does not read
   your scripts for this: you do. When a proposed suite reaches the runner
   through `make`, a script, `npm`/`yarn`/`pnpm` or any wrapper, adopt also
   proposes a suite named `direct` that calls the detected runner itself,
   with the line "a wrapper can hide the runner's exit code (a pipe, `||
   true`, make `-`); this suite calls the runner directly". It claims
   nothing about the wrapper; you find out.

   Read the chain, one level at a time, and stop at the runner (`go test`,
   `cargo nextest`, `pytest`, `vitest`, `mvn test`, `dotnet test`):

   1. `prova.toml` `run`: a pipe here is safe (prova adds `pipefail`).
   2. If it calls `make <target>`: read the recipe lines of that target,
      the targets it depends on, `$(MAKE) t` and `make -C dir t`, and the
      `SHELL`, `.SHELLFLAGS` and `.IGNORE` lines of the Makefile.
   3. If it calls `npm test`, `yarn test` or `pnpm test`: read the
      `pretest`, `test` and `posttest` scripts in `package.json`.
   4. If it calls a script (`./test.sh`, `scripts/ci.sh`): read the script,
      including what it sources and calls.
   5. At each line that runs the runner, or that the runner's exit passes
      through, check the list below.

   Swallows the exit (fix, or bypass with `direct`):

   | Shape | Example | Fix |
   |---|---|---|
   | pipe without pipefail | `go test ./... \| tee out.txt` | `set -o pipefail` in the script, or `SHELL := /bin/bash` and `.SHELLFLAGS := -o pipefail -c` in the Makefile, or call the runner directly |
   | `\|\| true`, `\|\| :`, `\|\| echo ...` | `pytest \|\| true` | drop it, or run the runner directly |
   | `; true`, `; exit 0` | `go test ./... ; exit 0` | drop it |
   | make `-` prefix | `-go test ./...` | drop the `-` |
   | `make -i` or `-i` | `$(MAKE) -i test` | drop the flag |
   | `make -k` | `$(MAKE) -k test` | drop the flag |
   | `.IGNORE` with no target (every line) | `.IGNORE:` | remove it |
   | `.IGNORE: target` (that target's lines) | `.IGNORE: test` | remove the target from it |
   | `if` without a failing else | `if go test ./...; then echo ok; fi` | `else exit 1`, or `go test ./... \|\| exit 1` |

   Fine, leave it:

   - `exit $${PIPESTATUS[0]}` (or `${PIPESTATUS[0]}` in a script) after the
     pipe: the runner's own exit is kept;
   - `set -o pipefail` (script) or `.SHELLFLAGS := -o pipefail -c` with a
     bash `SHELL` (Makefile) before the pipe;
   - a step that is not the runner: `rm -f log || true`, `mkdir -p out || true`,
     `go vet ./... || true` (a lint is not the tests; just do not count it as
     one);
   - `set -e` at the top of a script with the runner as a plain line.

   Worked examples:

   ```make
   test:
   	go vet ./...
   	go test ./... | tee test.out     # swallows: tee's exit is the recipe's
   ```

   Fix: `go test ./... | tee test.out; exit $${PIPESTATUS[0]}`, or run
   `direct` (`go test -json ...`). `go vet ./...` is another step: the
   direct suite is the runner, never the vet.

   ```make
   test:
   	-pytest tests/                   # swallows: make ignores the failure
   ```

   ```make
   .IGNORE:                           # swallows every recipe line
   test:
   	cargo test
   ```

   ```sh
   #!/bin/sh
   set -o pipefail
   npm run build || true              # fine: not the runner
   vitest run | tee out.log           # fine: pipefail keeps vitest's exit
   ```

   Suggest edits to the user's scripts only as suggestions the user makes:
   say the file, the line and the one-line change. Never edit them to
   adopt prova (0013). The usual answer is to run the `direct` suite, or to
   write that call into `prova.toml` yourself.

   The live signal that something swallowed an exit is a run note: `N
   failing test(s) were reported in the output (or in a result file (<path>)),
   but the command exited 0, so the run passed`. If you see it after
   adopting, a pipe or `|| true` is still in the chain: go back to the
   checklist, or switch the suite to `direct`.

   prova runs a suite's own command string with `pipefail` (`bash -o
   pipefail -c`, or `sh` with `set -o pipefail` when that shell takes it),
   so a pipe written in `prova.toml` is honest; a pipe inside a script or
   a recipe is not reached. Without bash or a pipefail shell the run says
   `pipes in this command can hide a failing exit: install bash or remove
   the pipe`.

   A script that prints its own verdict (a QEMU boot, a smoke script) and
   exits 0 after a failed step: make the suite command check the line, so
   the exit says it:

   ```toml
   [suite.boot-qwen]
   run = "scripts/boot-qwen.sh | grep -q '^boot-qwen: ok$'"
   ```

   `grep -q` exits 1 when no line matches, and `pipefail` keeps a failing
   script's own exit. The old `pass = ` and `fail = ` keys are gone: a
   `prova.toml` that still has them is a usage error (exit 2) that names
   the key. Pick a line only a success prints: any line from any process
   counts (a debug `echo`, `set -x`).

   What prova does read in the output is detail and notes: per-test
   results, the first failure live, `note:` lines such as `no test was
   seen`. A note never changes the verdict; act on it by fixing the chain
   above. Do not declare anything for a suite prova already sees at a
   higher level.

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
