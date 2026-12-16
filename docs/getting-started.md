# Getting started

## Install

One static binary, no daemon. Linux (x86_64, aarch64) and macOS (Apple
silicon, Intel).

### Install script

```sh
curl -fsSL https://raw.githubusercontent.com/fals/prova/main/install.sh | sh
```

It downloads the latest release for your OS and CPU, checks its SHA-256
checksum and installs `prova` into `~/.local/bin` (it says so if that
directory is not on your `PATH`). To pin a version or choose the directory,
set the variables on the `sh` side of the pipe:

```sh
curl -fsSL https://raw.githubusercontent.com/fals/prova/main/install.sh \
  | PROVA_VERSION=v0.4.2 PROVA_INSTALL_DIR=/usr/local/bin sh
```

The tarballs and their checksums are also attached to each
[GitHub release](https://github.com/fals/prova/releases).

### Docker

`ghcr.io/fals/prova` (tags `v0.4.2` and `latest`, amd64 and arm64) contains
only the static binary: no shell and no toolchain. prova runs your
project's own test command, so it must live where that toolchain is.
`docker run ghcr.io/fals/prova` can therefore only print its version; to
use it, copy the binary into the image where your tests run
(devcontainer, CI image, agent sandbox):

```dockerfile
FROM rust:1.95            # your project's own build image
COPY --from=ghcr.io/fals/prova:v0.4.2 /prova /usr/local/bin/prova
```

To take the binary out of the image without a Dockerfile:

```sh
id=$(docker create ghcr.io/fals/prova:v0.4.2)
docker cp "$id":/prova ~/.local/bin/prova
docker rm "$id"
```

Prefer a version tag over `latest`, so an image rebuild does not change
prova under you.

### From source

```sh
cargo install --git https://github.com/fals/prova --tag v0.4.2 prova-cli
```

### Shell completion

TAB completes commands, options, suite names from `prova.toml`, recent run
ids and experiment names:

```sh
echo 'source <(prova completions bash)' >> ~/.bashrc          # bash
echo 'source <(prova completions zsh)' >> ~/.zshrc            # zsh
echo 'prova completions fish | source' >> ~/.config/fish/config.fish
```

Every command's `--help` ends with examples (`prova output --help`).
Commands that read a run (`output`, `events`, `wait`) default to the
latest one, so `prova output` shows what the last run printed.

### Platform notes

On macOS, prova watches test processes through `ps` instead of `/proc`,
and a test's sockets through `lsof` (installed with macOS; without it, sizes
see processes only).
Some checks need counters macOS does not give: a pass whose command used
no CPU at all is not flagged there; a quiet loop of commands that each
last milliseconds can look idle and be reported as a stall; sizes have no
process start times there.

## Five minutes on an existing project

```
cd your-project
prova run -- make test          # any command; zero config; history starts now
prova init                      # skills for agents + AGENTS.md section + .gitignore + Claude Code guard hook
prova adopt --write             # proposes prova.toml from what it finds
prova adopt --verify default --filter <a real test name>
```

Then, in the fix loop (humans and agents alike):

```
prova run default --until first-failure   # first failure, slow test, stall, or end
prova run default --until done            # the result; `next:` continues if it takes longer
prova run small medium lint --until done  # several suites in one command: a line each, the full output only for one that did not pass
prova run default --select <test>
prova history <test>            # new failure, flaky, or pre-existing?
prova output <run>              # the kept excerpt; --test <name> for one failing test's output
prova run default --repeat 5    # is it flaky? each test's tally over 5 runs
prova sizes                     # small / medium / large by what each test used
prova slowest                   # the slowest tests, p50 and p95 from history
prova quarantine add <test> --reason "..."   # mark a known-flaky test, in the open; its failure still fails the run
```

While a run goes, failures print as they happen. On a terminal a live line
below them shows the elapsed time, the counts and the test running now (or
the command's latest output line, when prova cannot see individual tests);
it is erased before the result. Agents and CI logs get compact output: no
live line, one progress line every 30 s.

Sizes are explained in [Test sizes](#test-sizes-why-they-matter) below.

A run whose results were not real (a broken fixture, a stale report) can be
taken out of every test's history: `prova forget <run> --reason "..."`.

Hidden detail behind the project's own command (`pytest -q`, Go's test
cache)? Opt in per suite, never by default:

```toml
[suite.make]
run = "make test"
inject = ["pytest-reportlog"] # every test live; or "pytest-junit", "go-nocache", "gotestsum-json"
                              # also: prova run --inject <recipe> -- <command>
```

The exit code is the verdict ([ADR 0041](adr/0041-the-exit-code-is-the-verdict.md)):
exit 0 passes, any other exit fails, and 126 or 127 (the command could not
run) is an error. What prova reads in the output (per-test results, the
first failure live, history) never changes it; when the output disagrees
with the exit, the run says so in a `note:`. A command that is no test
framework but prints its own verdict (a QEMU boot that ends with
`boot-qwen: ok`) makes its exit code say it:

```toml
[suite.boot-qwen]
run = "scripts/boot-qwen.sh | grep -q '^boot-qwen: ok$'"
```

A suite command runs with `pipefail` (`bash -o pipefail -c`, or `sh` with
`set -o pipefail` when bash is missing and `sh` takes it), so `grep -q`
exits 1 when no line matches and a failing script keeps its own exit. With
neither, the run notes that pipes can hide a failing exit. A pipe inside a
script or a Makefile recipe is the script's own: behind `make`, a script or
`npm`, `prova adopt` always also proposes a suite that calls the detected
runner directly (a wrapper can hide the runner's exit code: a pipe,
`|| true`, make's `-`), and the prova-adopt skill teaches an agent to read
that chain and fix it. prova does not read your scripts. The old
`pass` and `fail` keys are gone: a `prova.toml` that still has them is a
usage error (exit 2) that names the key.

Every test live with its duration (native level): Rust via cargo-nextest's
libtest JSON (`prova adopt` proposes it when nextest 0.9.66+ is installed), Go via
`go test -json`, Python via `inject = ["pytest-reportlog"]`, Vitest via
`inject = ["vitest-stream"]` plus `--reporter=default --reporter="$PROVA_VITEST_REPORTER"`
in the suite command (the reporter runs in Vitest's main process, so starts and
early failures arrive at Vitest's own reporting cadence, at times a few seconds
late).

Exit codes: 0 passed, 1 test failure, 2 usage, 3 stall/killed,
4 prova or infrastructure error, 5 still running (also while a first failure or slow test is shown).

## Test sizes: why they matter

Agents write tests faster than anyone reviews them, and the easy test to
write is a broad one: start the server, the database, the queue, then
check one function. Each such test costs seconds of CPU and real
processes, fails when a port is taken or a container starts slowly, and
the fix loop runs the suite dozens of times a day. CPU, CI minutes and the
agent's own time are limited; a suite that grows this way gets slower and
flakier with every change, and nobody notices until it is expensive to
undo.

Size is the measure that tells. It is what a test **uses**, never how long
it takes ([Software Engineering at Google, ch. 11](https://abseil.io/resources/swe-book/html/ch11.html);
[ADR 0025](adr/0025-sizes-by-resources.md)):

| Size | Processes | Network | Also |
|---|---|---|---|
| small | one, the test's own | none | no disk, no sleep |
| medium | several, one machine | `localhost` only | a local database, temp files |
| large | any | other hosts | end-to-end |

A fast test that starts a database is medium; a slow pure computation is
small. Size is not scope: a "unit" test that talks to a local database is
medium, an "integration" test of two in-process components is small. Small
tests run in milliseconds, in parallel, with the same result every time:
most of a suite should be small (Google's rough guide is 80/15/5).

What prova does for you, on every run, with no configuration:

- **Observes what each test used:** its processes (with when they started)
  and its sockets, local or to another host. A test is held to what started
  in its own process (one process per test, as nextest runs them) or while
  it was the only test running; prova never charges one test for another's
  resources. Tests too fast to isolate take what their whole run used:
  small when the run used nothing beyond the test runner, otherwise a bound
  that names it ("medium or less: the run started postgres").
- **Names what to fix.** `prova sizes` counts small, medium and large tests
  and lists each medium or large one with the reason: `started postgres`,
  `2 local socket(s)`, `connected to 10.0.3.7:5432`. Replace that dependency
  with an in-process fake and the test becomes small; prova sees it on the
  next runs. `prova history <test>` shows one test's size and why.
- **Warns when the suite drifts:** fewer than 60% small tests among those
  with an observed size gets a warning in `prova sizes`.
- **Keeps a fast suite fast.** A suite declared `size = "small"` in
  `prova.toml` gets a run note when one of its tests starts a process or
  opens a socket, naming it, so a slow test does not slip into the inner
  loop.
- **Bounds time by size.** Until history exists, a small test is called
  slow after 1 s (medium 30 s, large 5 min; 20 s with no size declared), a
  quiet run stalls after 20 s (60 s, 5 min; 20 s with no size declared), and a test is killed at 60 s
  (300 s, 900 s). A hung test costs seconds, not a CI timeout. Tests run
  through a container client (`docker run`, `kubectl exec`) are out of
  sight: prova records no size for them.

What prova cannot see: a socket opened and closed between two samples
(every 0.5 s), and sleeps or timers. So small means "no other process or
socket seen", and needs 3 runs; medium and large are evidence. "Unknown"
means prova could not observe at all, for instance when the framework's
output reached it all at once at the end. Split small tests into their own
suite and run that one in the fix loop:

```toml
[suite.small]
run = "cargo test --lib"
size = "small"

[suite.medium]
run = "cargo test --tests"
size = "medium"
```

```
prova run small --until first-failure   # the inner loop: seconds
prova run medium --until done           # before a PR
prova sizes                             # what to make smaller
```

## Is the change better?

Speed, step counts, accuracy: one procedure. See what a command yields, then
declare the experiment before measuring.

```
prova exp metrics -- go test -run '^$' -bench . -count 3       # BenchmarkX.ns_per_op, wall_ms, ...
prova exp new speed --hypothesis "sieve beats trial division" \
  --metric BenchmarkCountPrimes.ns_per_op --min-effect 5% -- go test -run '^$' -bench . -count 3
# change code (uncommitted; baseline is HEAD)
prova exp candidate speed
prova exp run speed             # ABBA trials, Mann-Whitney + Hodges-Lehmann CI, verdict
prova exp status speed          # verdict first; every metric, the test once decided; next: last
prova exp status speed p95      # several experiments: a short block each, the worst exit code
prova exp trials speed --since 8   # trials finished after trial 8
prova exp list                  # every experiment's latest verdict, newest first
prova exp list speed --running  # a name pattern; only running; --since 2h for recent ones
prova exp log speed             # what failed: a trial, the setup, the oracle
prova exp export speed          # every trial and sample behind the verdicts, as JSON
```

Native benchmark output is read directly (`go test -bench`, criterion,
pytest-benchmark, Vitest bench, JMH, BenchmarkDotNet); anything else prints
`{"metric": "accuracy", "value": 0.93}` lines. Use `--better higher` for
accuracy or throughput, `--setup "npm ci"` when the checkouts need
dependencies installed: it runs once in each variant's checkout (the
baseline's and the candidate's snapshots), with network.

By default a candidate may change anything but tests, benchmarks, build files and
expected data. When the change needs one of those (a new dependency in
`go.mod`), allow it with `--change go.mod` (a glob, repeatable);
`--change-only` limits the candidate to those paths. Trials and the oracle
see the session's environment; arms are not sandboxed (ADR 0037), so read
the candidate's diff.

An ACCEPT makes the candidate the new best only if it beats the current
best. To go back after one that turned out wrong:
`prova exp best speed baseline --reason "..."`.

## Specification first

For algorithms and protocols, state what a correct answer is before writing
code, check that statement, and let it judge (skill `prova-spec`). To review
someone else's change the same way, against a stated contract with
replayed counterexamples, use skill `prova-review`.

Why: an agent that writes the code, the tests and the success criterion in
one go can always declare success, and a faster wrong answer looks like a
win. A specification written and checked first is a judge the candidate
cannot edit: prova freezes it by content hash and rejects any candidate
that violates it before measuring anything.

prova runs any checker as the oracle; it embeds none. Which one to use:

| Tool | What it is | Use it when | Needs |
|---|---|---|---|
| [Quint](https://quint.sh) (Informal Systems) | [TLA+](https://lamport.azurewebsites.net/tla/tla.html)'s logic (Lamport's Temporal Logic of Actions: state, actions, invariants) in a typed syntax close to code, with a simulator, a test runner and traces to replay against the implementation | the default: state machines, protocols, allocators, reference answers | Node; `npm i -g @informalsystems/quint` (prova's CI uses 0.33.1) |
| TLA+ | the original language, with the TLC and [Apalache](https://apalache-mc.org) model checkers | the project already has TLA+ specifications | Java |
| [Lean](https://lean-lang.org) | a proof assistant: an executable definition plus theorems checked at build time | a property needs a proof for every input, not a bounded check | [elan](https://github.com/leanprover/elan); `lake build` is the oracle |
| A frozen labelled dataset | the expected output for each input | accuracy objectives (classification, ranking, extraction) | nothing |

Quint's simulator (`quint run`) samples behaviours at random; `quint verify`
checks exhaustively through Apalache and needs Java. prova's own run and
experiment lifecycles are Quint specifications in `spec/`, replayed against
the Rust engine ([ADR 0011](adr/0011-formalization-quint-not-lean.md),
[ADR 0015](adr/0015-spec-first-experiments.md)).

```
quint run spec/ipam.qnt --invariant safety        # the specification holds
prova run conformance                                # the implementation follows it
prova exp new ipam-fast --hypothesis "free list makes ADD O(1)" \
  --spec spec/ipam.qnt --oracle "make conformance" \
  --metric add_ns --better lower --min-effect 10% -- ./bench-add.sh
```

The specification is frozen with the protocol; a candidate that fails the
oracle is rejected without being measured.

## Coding agents

`prova init` puts the skills and instructions where each harness looks
([research, with sources](research/04-agent-harnesses.md)):

| Writes | Read by |
|---|---|
| `.agents/skills/` | Codex, GitHub Copilot, Cursor, Gemini CLI, Antigravity, OpenCode, Amp, Kimi Code, pi, Goose, Devin (Windsurf), Roo, Zed, Factory, Warp |
| `.claude/skills/` | Claude Code, Cline, Kimchi (and Copilot, Cursor, OpenCode, Amp, Goose) |
| `.kiro/skills/`, `.junie/skills/` | Kiro, Junie: only when `.kiro/` or `.junie/` already exists |
| a prova section in `AGENTS.md` | nearly every harness; it says where the skills are |
| the same section in `CLAUDE.md`, `GEMINI.md`, `.cursorrules`, `.rules`, `.windsurfrules`, `.clinerules`, `.github/copilot-instructions.md` | only where the file already exists: a `CLAUDE.md` makes Claude Code skip `AGENTS.md`, Gemini CLI reads `GEMINI.md`, Zed reads only the first of these it finds |
| a `prova guard` PreToolUse hook in `.claude/settings.json` (merged; other settings kept) | Claude Code: before each Bash call, blocks prova output piped into other commands or sent to a file or `/dev/null`, reads of `prova.db`, and a `prova.toml` suite's command run without prova, naming the prova command to use. It does nothing where `prova` is not on PATH, so a clone without prova still works; `prova init` warns when that is the case |

It creates none of those instruction files, so it never hides `AGENTS.md`
from another harness, and it writes no MCP configuration (the skills drive
the CLI). Aider reads nothing by itself: start it with
`aider --read AGENTS.md`. Running `prova init` again updates the section in
place.

## For MCP clients

```
prova mcp                       # stdio; tools run_start, run_wait, run_status, run_cancel, test_history
```

Example Claude Code config: `claude mcp add prova -- prova mcp`.

## In CI

prova needs no service in CI: keep its home in the job and persist it.

```yaml
# GitHub Actions
- uses: actions/cache@v4
  with:
    path: .prova-home
    key: prova-${{ github.ref_name }}-${{ github.run_id }}
    restore-keys: prova-${{ github.ref_name }}-
- run: prova run --json -- make test
  env:
    PROVA_HOME: ${{ github.workspace }}/.prova-home
    PROVA_ACTOR: github-actions
```

```yaml
# GitLab CI
test:
  variables:
    PROVA_HOME: $CI_PROJECT_DIR/.prova-home
  cache:
    key: prova-$CI_COMMIT_REF_SLUG
    paths: [.prova-home/]
  script:
    - prova run --json -- make test
```

Parallel jobs saving the same cache overwrite each other (last save wins), and
SQLite must not be shared by several writers over network storage (NFS,
ReadWriteMany volumes): give each job its own home, or one writer per volume.

## What prova stores

One central home per user: `~/.local/share/prova` (or `PROVA_HOME`),
with one SQLite file per repository plus a small catalog. Clones and
worktrees of the same repository (same first commit) share one history; the
workspace itself keeps nothing. Each run records the worktree it ran in:
`prova status` lists the runs of the worktree you are in (`--repo` lists
every worktree's), and a run is compared with the last pass of its own
worktree, else of an ancestor commit. `prova status --all` and `prova flaky
--all` look across every repository you work on. Every run records where it ran
(host, pod, node, actor: `PROVA_ACTOR`, CI job or user).

Commands and output are stored as given, with owner-only permissions:
treat the home like a log directory and do not share it. A store left in a
workspace `.prova/` by an older prova is imported on first use. If the home is
not writable, prova falls back to `<workspace>/.prova/` and says so.
