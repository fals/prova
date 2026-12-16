---
name: prova-review
description: Reviews a change (PR, MR, commit range or local diff) against a stated contract instead of a list of things that could go wrong. Use when asked to review a change to a protocol, state machine, migration, lock, cache, allocator, scheduler, retry or rollback path, or any code whose correctness can be stated as properties; when a finding must come with a reproducible counterexample; or when review comments must be posted to GitHub or GitLab.
---

# Contract-driven review

A review finding says **which property failed, on what concrete input, along
which code path, and how to reproduce it**. "This could race" is a question,
not a finding. This skill turns a diff into findings of that kind, with the
`prova-spec` method (specification as oracle) and prova runs as evidence.

Bounded model checking and counterexamples find bugs; they do not prove the
change correct. A small model is valid only for the surface it covers, and
a model and implementation tests that pass separately are not conformance:
their fixtures can share the model's blind spots. So every review states
what was covered, how, and what was not. Say so in the report.

Defaults, unless the human says otherwise:

- No edits to the user's worktree, no commits, no fixes to production code.
- No remote writes. Comments are a local dry run until the human approves
  posting them.

## 1. Scope: read the change, keep the user's work

Pin the exact versions first; everything later refers to them:

```sh
gh pr view <n> --json baseRefOid,headRefOid,files          # GitHub
glab mr view <n> -F json                                    # GitLab: diff_refs.base_sha/start_sha/head_sha
```

The base to compare with is the **merge base**, not the tip of the target
branch: GitHub's `baseRefOid` is the tip, so use `git merge-base
<baseRefOid> <head_sha>`; GitLab's `diff_refs.base_sha` already is the merge
base. For a local diff, `git merge-base` and `git rev-parse HEAD` give base
and head.

Fetch the head first (it may come from a fork), then work in separate
worktrees, never in the user's (it may have uncommitted changes):

```sh
git fetch origin pull/<n>/head                 # GitLab: merge-requests/<n>/head
git worktree add --detach ../review-<n>-head <head_sha>
git worktree add --detach ../review-<n>-base <merge_base>
```

Run the project's tests now, before adding anything, the same command in
both worktrees: its suite (`prova run <suite> --until done`) or, without a
`prova.toml`, `prova run -- <its test command>`. A test that fails on both is
**pre-existing**: report it apart, not as a finding of this change
(`prova history <test>` before calling a failure new or flaky). A test
that fails only on the head is already a finding.

Read the diff (`git diff <base_sha>...<head_sha>`) and only the code it
touches or calls. List the stateful behaviour it changes: what is stored,
which events change it, in what order they can arrive.

## 2. Contract: state it before judging

Write the contract in a few sentences of plain language, with the project's
concrete identities (addresses, ports, ids, file names from its fixtures,
never `x` and `y`):

- **State:** what the change keeps (maps, queues, locks, files).
- **Actions:** what can happen, including failures and retries.
- **Properties:** what must always hold (safety) and what must eventually
  happen (liveness).
- **Assumptions:** what you take as given (single writer, ordered delivery).

Show it to the human before going further when any property or assumption is
your guess rather than the code's, the docs' or the PR's. A wrong contract
produces confident, wrong findings; this is where that is cheap to fix.

**No human to ask** (a delegated or unattended review): go on, but mark each
guessed property, assumption and judgment-call exclusion `unconfirmed`, list
them first in the report, and turn a guess that decides a finding or an
exclusion into a gap rather than settling it yourself.

## 3. Coverage manifest: what the model must cover

Before modelling, write the rows: the **real surface** of the component the
diff touches, from the code, not from the model: every public action (exported
function, handler, command), every event and writer kind (who else changes
the same state: sweepers, watchers, retries, other replicas), identity rules
(what makes two objects the same; can one be recreated), initialization
paths (empty start, state loaded at startup), failure and rollback paths,
lifecycle cleanup.

Fill each row's status while you model (step 4); every row has exactly
one before step 5 starts:

- **modelled:** the Quint action or scenario that represents it;
- **excluded:** with the reason, agreed with the human when it is a judgment
  call;
- **gap:** neither yet.

A gap fails visibly: the report's headline gives the counts (`coverage: 4
modelled, 1 excluded, 3 gaps`), lists each gap, claims no property that
touches it, and the review cannot conclude "no blocking issues" or approve
while any gap remains; findings on covered rows are still reported. Then apply the **mutation families** to
every modelled row: stale and duplicate events, out-of-order versions,
unrelated writers, recreated identities, an outcome applied twice, skipped or
pre-populated initialization, retry exhaustion, cleanup after partial
failure. Each family becomes a negative control (step 4) or an exclusion
with its reason. Format and the worked example's manifest:
[references/coverage.md](references/coverage.md).

## 4. Freeze the oracle: a small model of the change

Write a small Quint model of the **change as written** (skill `prova-spec`
for the language and the checker), checked against the contract's
properties as invariants. Put it in the head worktree under `review/spec/`.
Worked example: [examples/snat.qnt](examples/snat.qnt), a NAT gateway
change that keeps each flow's source port as its public port without
checking that another flow already holds it.

Each model has three kinds of scenario (`run ...Test`), and the manifest
says which rows each one covers:

- **Safe controls:** inputs where the change is right. They must pass. A
  model whose controls fail is wrong, and nothing it reports counts.
- **Counterexamples and negative controls:** deterministic scenarios that
  violate a property, with the expected and actual values in comments; one
  per mutation family that applies (ordering, duplication, initialization,
  failure cleanup, identity), not only the obvious breach.
- **Random exploration:** `quint run --invariant <property>` over small
  constants, for the cases nobody listed.

State invariants on the **fields each code path reads**, not only an
aggregate: a capacity count can stay right while a reservation becomes
invisible to the path that confirms it. One invariant per field a predicate
or branch depends on.

Freeze the model once the controls pass: never weaken a property so the
change passes. If the contract was wrong, say so, fix the contract, and start
the model again.

Also model the fix the contract asks for (in the example, `stepFixed`, an
allocator that takes a free port) and explore it: no violation shows the contract can be
met, so a violation of the change is about the change, not the property.

Explore the **base** too (the code before the change, as its own step
action). A property the base already violates is a pre-existing bug, not a
finding of this change, and it will also break the fix's exploration: track
that property in its own invariant, report it as pre-existing, and judge the
change and the fix on the rest. Moving it to its own invariant is not
weakening it; dropping it would be.

Run the model through prova so each check has a run id (`prova run --`
needs no `prova.toml`, so nothing tracked changes). A `quint run` shows no
individual test, so prova judges it by its exit code and notes `no test was
observed`; that is expected here. The run id records the check, and its
result is `model-only` evidence (step 6):

```sh
cd review/spec
prova run -- quint test snat.qnt
prova run -- quint run snat.qnt --step stepFixed --invariant onePortOneFlow --max-steps 10 --max-samples 1000
prova run -- quint run snat.qnt --invariant onePortOneFlow --max-steps 10 --max-samples 1000
```

The last run failing with a `[violation]` line is a candidate finding. It
prints `--seed=... --backend=...`: rerun the same command with both to
reproduce the trace (the seed depends on the backend and `--max-steps`;
`--seed` alone runs one sample). A typecheck error, a `quint` crash or a
missing tool is a **tooling failure**, not a finding: fix the model or report
the gap.

## 5. Conform: replay through the real code

A model violation is a hypothesis about the code. Confirm it through the
project's **public API**, in its own test framework, with the same concrete
inputs: a test in the head worktree, named so it can be selected
(`TestReviewSamePortTwoHosts`, `test_review_same_port_two_hosts`).

The test asserts the contract (the right answer), so it **fails on the
head** when the finding is real, and its failure message gives expected and
actual values:

```text
10.0.0.5:40000 and 10.0.0.6:40000 both got 203.0.113.7:40000
```

Add each safe control as a test too: it must pass on the head. Run only the
review tests, through prova:

```sh
prova run -- go test -v -run '^TestReview' ./nat/   # counterexamples fail, controls pass
```

Their failures are the counterexamples, not regressions; the project-suite
comparison of step 1 ran before they existed, so it stays clean.

Deterministic reruns must give the same expected and actual values. If they
do not, the finding is about timing: say so, and give the run ids of both.

**Replay generated traces too**, not only the hand-written counterexamples:
generate traces from the model and drive the implementation through its
public API, comparing every state field after every step (skill
`prova-spec`, [conformance](../prova-spec/references/conformance.md)). A
mismatch either way is a result:

- the implementation does what the model says it should not: a finding;
- the implementation reaches a state the model cannot produce: a **coverage
  gap**. Revise the model and the manifest, then replay again. It never
  raises confidence.

Practicalities:

- Generate traces through prova too (`prova run -- quint run ... --mbt
  --out-itf 'review/traces/t_{seq}.itf.json'`), so the seed and the run id
  are in the packet.
- Pass the trace directory to the test by an environment variable
  (`REVIEW_TRACES=review/traces prova run -- go test -v -run
  '^TestReviewReplay$' ./pkg/`), one subtest per trace, so `prova history`
  lists each.
- `mbt::actionTaken` is the name of the innermost action that fired
  (`renewFixed`, not `step`): the driver maps every action of every step
  variant, and fails on a name it does not know.
- **Give the driver a negative control:** replay the fix model's traces
  against the head code. They must diverge exactly where the fix behaves
  differently; a driver that matches them too checks nothing.

Passing model tests plus passing unit tests are not this evidence; keep
replay results apart from narrower unit or property tests.

**Check the oracle ran its checks.** Run the replay verbosely (`go test
-v`, `pytest -v`) so passes are visible. Before reading it as evidence:
prova's summary counts are above zero, and for each expected test,
`prova history <test>` lists the replay's run id with its result. `go test -run` with a pattern that matches nothing exits 0 (`no tests
to run`), and prova notes `no test was observed`: that run is not evidence.
A renamed, missing or unselected test is a tooling failure. Keep test names
stable between base and head, or map them explicitly in the packet. A test
that calls what the change adds does not compile on the base: put checks
meant for both (pre-existing bugs) in their own file, and copy only that
file to the base worktree.

## 6. Label the guarantee

Every finding, and every "holds" result, carries exactly one label:

| Label | Means | Example |
|---|---|---|
| `model-only` | bounded exploration of the model; no replay yet | a liveness issue that needs a real cluster |
| `replayed` | the real code path, through the public API, gave this answer | the two-hosts test fails on head with the concrete values |
| `injected` | the real code, with a fake at one boundary to force a failure | a fake lock whose unlock fails; a fake dataplane |
| `environment` | checked in the real external environment | the e2e test against a running cluster, with its run id |

A blocking finding is `replayed`, `injected` or `environment`, or it is
explicitly `model-only` with what a replay would need. Never present a
finding only because it seemed plausible, never imply evidence you did not
run, and never conclude "safe by inspection" from any one label: a
`model-only` hold says nothing about the code, a `replayed` hold says
nothing about rows the manifest excludes.

A performance experiment cited in the change is evidence about its metric
only. It is correctness evidence only when its oracle ran named checks on
both arms (`specification: holds on both arms (oracle ...: the same N
test(s) passed on each)`). An oracle that shows no test gets no verdict
(ADR 0042); an older run's `by exit code only` is not evidence.

## 7. Report

Minimize: one finding per root cause. Several failing subtests from one
cause are one finding; a Go parent test (`TestReview`) failing because its
subtests failed is not another one. Tooling failures and pre-existing
failures go in their own short sections.

Each finding:

```markdown
### <property> violated: <one line>
**Evidence:** replayed (prova run 5f1e2d3c) · model counterexample `samePortCounterexampleTest`
**Where:** nat/snat.go:57 (head 1a2b3c4)
**What happens:** 10.0.0.5:40000 and 10.0.0.6:40000 both get public port
203.0.113.7:40000; the contract requires a port no open flow holds.
**Why it matters:** replies meant for 10.0.0.6 can be delivered to 10.0.0.5.
**Reproduce:** `prova run -- go test -v -run '^TestReviewSamePortTwoHosts$' ./nat/`
**Fix direction:** keep the source port only when it is free; otherwise allocate one.
```

Then the **abstraction boundary**, in three short lists: what the model
shows (properties, bounds, constants), what it does not (excluded and gap
rows of the manifest), and which real inputs and events the replay
actually drove.

Then the packet, in the head worktree under `review/`: the contract, the
coverage manifest, the model files, the replay tests and trace driver, the
run ids (model, explore, replay on head, suite on head and base), seeds,
and the comment payloads (next step). The
human gets the report and the path; nothing is committed.

## 8. Comments: dry run, then post only on approval

Anchor each finding to a line **the diff adds or changes**, on the new side,
at the head you reviewed. An inline comment is short: the broken property,
the concrete input, expected against actual, the test that shows it and its
prova run id, the evidence label, one line of fix direction. The full
report stays in the packet. Write the payloads to `review/comments.json` and
the Markdown preview to `review/comments-preview.md`, and show the preview; that is the dry run, and it writes nothing remote.
Payload shape, anchor checks and the GitHub and GitLab calls:
[references/comments.md](references/comments.md).

Post only when the human approves these comments, in this conversation. Then,
immediately before posting:

1. The PR's current head equals the reviewed `head_sha`. If it moved, stop:
   re-anchor and show the preview again.
2. Each anchor line is still in the diff at that head.
3. No existing comment carries the finding's marker (`<!-- prova-review:<id> -->`):
   a retry must not post twice.

One discussion per finding. Report what was posted, with links.

## Report to the human

The contract in a few sentences, findings (label, run ids), the gap and
excluded rows of the coverage manifest, pre-existing and tooling failures
apart, and the sentence: bounded exploration found these counterexamples;
it is not a proof that the change is otherwise correct.
