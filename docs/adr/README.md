# Architecture Decision Records

Format: one file per decision, `NNNN-title.md`, sections Status, Context, Decision, Consequences, Alternatives.
Status values: Proposed, Accepted, Superseded by NNNN. An accepted ADR is never edited in substance; it is superseded.

Records 0001 to 0035 are **Accepted**, each on the date in its row. Later amendments are noted in each record's status line. Evidence lives in [`../research/`](../research/).

| # | Decision | Status | Deviates from README? |
|---|---|---|---|
| [0001](0001-architecture-overview.md) | Architecture: one Rust binary, skills as the face | Accepted 2026-11-22 | no |
| [0002](0002-formal-model.md) | Formal model of test, run, attempt, event | Accepted 2026-11-22 | no |
| [0003](0003-event-stream-and-junit.md) | prova event stream as core contract, JUnit XML as ingest and export | Accepted 2026-11-22 | refines "JUnit output" |
| [0004](0004-liveness-and-fail-fast.md) | Liveness from events, not wall-clock waits | Accepted 2026-11-22 | no |
| [0005](0005-test-sizes.md) | Small, medium, large test sizes | Accepted 2026-11-22 | no |
| [0006](0006-identity-history-flakiness.md) | Test identity, history, flake statistics | Accepted 2026-11-22 | no |
| [0007](0007-experiments.md) | Experiments: pre-registered protocol, trials, verdict | Accepted 2026-11-22 | no |
| [0008](0008-storage-sqlite.md) | Storage: SQLite single file | Accepted 2026-11-22 | no |
| [0009](0009-conduit-cli-plus-mcp.md) | Conduit: CLI core plus thin MCP facade | Accepted 2026-11-22 | **yes**: MCP is not primary |
| [0010](0010-deployment.md) | Deployment: static binary, container image as packaging | Accepted 2026-11-22 | **yes**: not container-only |
| [0011](0011-formalization-quint-not-lean.md) | Formalization: Quint spec, Lean deferred | Accepted 2026-11-22 | **yes**: Lean not used in v1 |
| [0012](0012-skills-packaging.md) | Skills: Agent Skills standard, workflow plus language skills | Accepted 2026-11-22 | no |
| [0013](0013-black-box-adoption.md) | Black-box adoption and fidelity ladder; amends 0001, 0003, 0004, 0005, 0012 | Accepted 2026-11-22 | refines "bring your own suite" |
| [0014](0014-central-store-and-server.md) | Central store partitioned by repository; local everywhere, server deferred; supersedes the location in 0008 | Accepted 2026-11-22 | **yes**: not per-workspace |
| [0015](0015-spec-first-experiments.md) | Spec-first experiments: the specification is the oracle; any objective; amends 0007, 0011 | Accepted 2026-11-22 | **yes**: Lean usable by projects |
| [0016](0016-distilled-output-no-log-files.md) | Distilled output: everything in SQLite, no log files after a run; supersedes raw-output parts of 0001, 0008, 0013 | Accepted 2026-11-22 | no |
| [0017](0017-no-false-passes.md) | No false passes: a pass needs evidence; amends 0004, 0013 | Accepted 2026-11-22 | no |
| [0018](0018-honest-history-and-live-nextest.md) | Honest history labels (one history per test, finished runs only) and live nextest; amends 0006, 0017 | Accepted 2026-11-23 | no |
| [0019](0019-one-command-per-intent.md) | One command per intent: `run --until`, harness-sized waits, no shell loops around prova; amends 0004, 0012 | Accepted 2026-11-23 | no |
| [0020](0020-oracle-evidence-and-stalls.md) | The oracle shows its work (baseline's oracle tests must pass on the candidate); a stall ends every wait; amends 0015, 0018, 0019 | Accepted 2026-11-23 | no |
| [0021](0021-verdicts-under-adversarial-candidates.md) | Verdicts under careless or adversarial candidates (scope, metric line counts, leaked processes); idle runtimes stall; amends 0004, 0007, 0015 | Accepted 2026-11-23 | no |
| [0022](0022-checkouts-load-and-impossible-results.md) | Read-only checked checkouts, hidden store, load checks, trusted references; impossible or skipped results are unverified; failing now beats flaky; amends 0006, 0017, 0021 | Accepted 2026-11-23 | no |
| [0023](0023-evidence-hygiene-and-experiment-isolation.md) | Unverified runs are no evidence; more unverified causes; build failure lines; failing-now scaled to the flake rate; `--change` adds; more arm isolation, drift check; amends 0017, 0021, 0022 | Accepted 2026-11-23 | no |
| [0024](0024-sandbox-retries-and-abba.md) | Sandboxed experiment arms (bubblewrap); retries decided by the last attempt; nextest early-exit detection; ABBA trials; amends 0002, 0007, 0017, 0023 | Accepted 2026-11-23 | no |
| [0025](0025-sizes-by-resources.md) | Test sizes come from the resources a test used (processes, network), never from its duration; amends 0005, 0013 | Accepted 2026-11-23 | no |
| [0026](0026-sizes-from-process-start-times-and-the-run.md) | Sizes from process start times and from the whole run; small says it is the absence of evidence; amends 0025 | Accepted 2026-11-24 | no |
| [0027](0027-quarantine-and-slow-tests.md) | Quarantine for known-flaky tests (store, reason, expiry, always listed); a left-out flaky test is warned about; `prova slowest`; amends 0017, 0018 | Accepted 2026-11-24 | no |
| [0028](0028-quarantine-sets-aside-only-what-it-explains.md) | A quarantine sets aside only what its tests explain (counts, crash lines, subtests, something else verified); marked everywhere; stall after 30 s with no size, running tests' time so far; amends 0004, 0027 | Accepted 2026-11-24 | no |
| [0029](0029-quarantine-accounts-for-every-error-and-hangs-in-the-first-wait.md) | A quarantine accounts for every error line (sections, summaries, kills); `-count` repeats are not retries; 20 s stall and slow defaults; containers stopped or warned about on cancel; amends 0004, 0024, 0028 | Accepted 2026-11-24 | no |
| [0030](0030-nothing-after-the-summary-and-named-selections.md) | A quarantine sets nothing aside after the tests' summary (real-output corpus); quarantines name a file when a name is shared; a fully named selection must run its test; container stalls and cancels; amends 0027, 0029 | Accepted 2026-11-24 | no |
| [0031](0031-quarantine-needs-one-runner-call-and-tests-keep-their-place.md) | A quarantine needs one test-runner call (make, scripts and chains are refused); a test keeps its place when names are shared; selections run what they name; container cancels and first-wait hangs; amends 0027, 0029, 0030 | Accepted 2026-11-25 | no |
| [0032](0032-revalidation-replicates-and-the-oracle-leaves-nothing-behind.md) | A revalidation replicates a hypothesis and adds no comparison to the Holm family, a failed replication withdraws the accept; the oracle runs on a throwaway checkout view; expected data and build scripts are harness files; recording a result reads only the p95; amends 0007, 0021, 0023 | Accepted 2026-11-25 | no |
| [0033](0033-places-are-checked-on-disk-and-quarantines-keep-them.md) | A test's directory is checked on disk (pytest ran where its file is, Vitest's root, a cargo test crate); a quarantine is per name and place; a pass inside a failed `-count` repeat is kept; amends 0029, 0031 | Accepted 2026-11-25 | no |
| [0034](0034-a-quarantine-never-turns-a-failed-run-green.md) | A quarantine never turns a failed run green, nor makes a pass look verified; it names known failures (`every failing test is quarantined`) and nothing more; the set-aside rules of 0028 to 0031 are removed; supersedes 0027 §4, 0028 §1, 0029 §1, 0030 §1, 0031 §1 | Accepted 2026-11-25 | no |
| [0035](0035-places-come-from-the-repository-and-containers-are-claimed-once.md) | Places come from the repository root; history compares like with like; containers are claimed once (cancel, first wait); experiments close runner configs; amends 0031 §2 and §4, 0033, 0032 §1 and §2 | Accepted 2026-11-25 | no |
| [0036](0036-a-flaky-flip-happens-within-one-suite.md) | A test is flaky when it passed and failed on the same code in the same suite (named suite or ad hoc command); a pass in another suite is history, not flaky evidence; amends 0018 §1 | Accepted 2026-11-26 | no |
| [0037](0037-prova-keeps-what-it-can-know.md) | prova keeps what it can know: containers killed only when named, a test's place only as its runner prints it, history per suite, experiments defend against honest mistakes not adversaries, no code in test processes, `exp export`; supersedes parts of 0018, 0021-0024, 0031-0033, 0035, 0036; restores 0029 §4 | Accepted 2026-11-26 | no |
| [0038](0038-same-content-same-code-and-stricter-outcomes.md) | The code version is the content (an edited tree equal to a commit is that commit); a pass while the command's processes still run is unverified; a cancelled run keeps what failed; a prova option after `--` exits 2; amends 0004, 0006, 0017 | Accepted 2026-11-26 | no |
| [0039](0039-experiment-views-and-the-shipped-guard.md) | `exp status` shows every metric (descriptive until decided: p and interval only after the verdict); typed `prova.exp-status.v1`; `exp trials`, `exp list` verdicts, short `exp wait` while running; `prova guard` hook installed by `prova init`; amends 0019, 0037 §6 | Accepted 2026-12-04 | no |
| [0040](0040-output-an-agent-reads-whole.md) | Output an agent reads whole: one final block per command; a run blocked on a lock is waiting, not stalled (`/proc/locks`, clocks paused); `prova run A B C` as a batch; status and last pass scoped to the worktree; declared `pass`/`fail` patterns; "did you mean" for guessed commands; verdict-first `exp status A B`, `exp list PATTERN`; noisy-baseline caveat; every change taught in the skills with an example; amends 0004, 0014, 0017, 0019, 0020, 0039 | Accepted 2026-12-11 | no |
| [0041](0041-the-exit-code-is-the-verdict.md) | The exit code is the verdict: nothing prova reads changes it (output, summaries, result files are detail and notes only); suites run with pipefail; behind a wrapper adopt proposes the runner directly and the adopt skill teaches reading the chain (it does not read scripts); no unverified pass, no `verified`, no declared pass/fail patterns; supersedes 0017 and 0040 §5; amends 0038, 0013 | Accepted 2026-12-11 | no |
| [0042](0042-an-oracle-must-show-its-checks.md) | An oracle holds only when it exited 0 and at least one of its tests was seen passing; a baseline oracle that shows no test ends the comparison without a verdict; `by exit code only` is gone; amends 0015, 0020 §1 | Accepted 2026-12-16 | no |

The deviations from the README were accepted with the records.
