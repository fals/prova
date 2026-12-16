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
change correct. Say so in the report.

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

## 3. Freeze the oracle: a small model of the change

Write a small Quint model of the **change as written** (skill `prova-spec`
for the language and the checker), checked against the contract's
properties as invariants. Put it in the head worktree under `review/spec/`.
Worked example: [examples/snat.qnt](examples/snat.qnt), a NAT gateway
change that keeps each flow's source port as its public port without
checking that another flow already holds it.

Each model has three kinds of scenario (`run ...Test`):

- **Safe controls:** inputs where the change is right. They must pass. A
  model whose controls fail is wrong, and nothing it reports counts.
- **Counterexamples:** deterministic scenarios that violate a property,
  with the expected and actual values in comments.
- **Random exploration:** `quint run --invariant <property>` over small
  constants, for the cases nobody listed.

Freeze the model once the controls pass: never weaken a property so the
change passes. If the contract was wrong, say so, fix the contract, and start
the model again.

Also model the fix the contract asks for (in the example, `stepFixed`, an
allocator that takes a free port) and explore it: no violation shows the contract can be
met, so a violation of the change is about the change, not the property.

Run the model through prova so each check has a run id (`prova run --`
needs no `prova.toml`, so nothing tracked changes):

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

## 4. Conform: replay through the real code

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

## 5. Classify the evidence

Every finding carries exactly one label:

| Label | Means | Example |
|---|---|---|
| `replayed` | the real code path, through the public API, gave the wrong answer | the two-hosts test fails on head with the concrete values |
| `injected` | the real code, with a fake at one boundary to force a failure | a fake lock whose unlock fails; a fake dataplane |
| `model-only` | the model violates the property; no replay yet | a liveness issue that needs a real cluster |

A blocking finding is `replayed` or `injected`, or it is explicitly labelled
`model-only` with what a replay would need. Never present a finding only
because it seemed plausible, and never imply live-cluster or production
evidence you did not run.

## 6. Report

Minimize: one finding per root cause. Several failing subtests from one
cause are one finding; a Go parent test (`TestReview`) failing because its
subtests failed is not another one. Tooling failures and pre-existing
failures go in their own short sections.

Each finding:

```markdown
### <property> violated: <one line>
**Evidence:** replayed (prova run 740c530d) · model counterexample `sharedIpCounterexampleTest`
**Where:** nat/snat.go:57 (head 1a2b3c4)
**What happens:** 10.0.0.5:40000 and 10.0.0.6:40000 both get public port
203.0.113.7:40000; the contract requires a port no open flow holds.
**Why it matters:** replies meant for 10.0.0.6 can be delivered to 10.0.0.5.
**Reproduce:** `prova run -- go test -v -run '^TestReviewSamePortTwoHosts$' ./nat/`
**Fix direction:** keep the source port only when it is free; otherwise allocate one.
```

Then the packet, in the head worktree under `review/`: the contract, the
model files, the replay tests, the run ids (model, explore, replay on head,
suite on head and base), seeds, and the comment payloads (next step). The
human gets the report and the path; nothing is committed.

## 7. Comments: dry run, then post only on approval

Anchor each finding to a line **the diff adds or changes**, on the new side,
at the head you reviewed. An inline comment is short: the broken property,
the concrete input, expected against actual, the test that shows it and its
prova run id, the evidence label, one line of fix direction. The full
report stays in the packet. Write the payloads to `review/comments.json` and
show a Markdown preview; that is the dry run, and it writes nothing remote.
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

The contract in a few sentences, findings (label, run ids), pre-existing and
tooling failures apart, what was not checked, and the sentence: bounded
exploration found these counterexamples; it is not a proof that the change is
otherwise correct.
