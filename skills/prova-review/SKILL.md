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

For a local diff, `git merge-base` and `git rev-parse HEAD` give base and head.

Work in separate worktrees, never in the user's (it may have uncommitted
changes):

```sh
git worktree add --detach ../review-<n>-head <head_sha>
git worktree add --detach ../review-<n>-base <base_sha>
```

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
Worked example: [examples/migration.qnt](examples/migration.qnt), a socket
restore whose lookup matches by peer IP only.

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

Run the model through prova so it has a run id. In the review worktree's
`prova.toml` (a scratch file in your worktree, not the user's):

```toml
[suite.review-spec]
run = "cd review/spec && for f in *.qnt; do quint typecheck $f && quint test $f || exit 1; done"

[suite.review-explore]
run = "cd review/spec && quint run migration.qnt --invariant ownReplacement --max-steps 10 --max-samples 1000"
```

```sh
prova run review-spec --until done
prova run review-explore --until done
```

`review-explore` failing with `[violation]` is a candidate finding; note the
`--seed` it prints, which reproduces the trace (`--seed` alone runs one
sample). A typecheck error, a `quint` crash or a missing tool is a
**tooling failure**, not a finding: fix the model or report the gap.

## 4. Conform: replay through the real code

A model violation is a hypothesis about the code. Confirm it through the
project's **public API**, in its own test framework, with the same concrete
inputs: a test in the head worktree, named so it can be selected
(`TestReviewSharedPeerIP`, `test_review_shared_peer_ip`).

The test asserts the contract (the right answer), so it **fails on the
head** when the finding is real, and its failure message gives expected and
actual values:

```text
restore 192.168.4.10:38222: want 192.168.4.26, got 192.168.4.53
```

Add each safe control as a test too: it must pass on the head. Run both
through prova, in the head and in the base worktree:

```sh
prova run -- go test -v -run '^TestReview' ./pkg/migrate/   # head: counterexamples fail, controls pass
prova run <suite> --until done                               # head: the project's own suite
```

In the base worktree, run the same project suite. A test that also fails on
the base is **pre-existing**: report it apart, not as a finding of this
change (`prova history <test>` before calling a failure new or flaky).

Deterministic reruns must give the same expected and actual values. If they
do not, the finding is about timing: say so, and give the run ids of both.

## 5. Classify the evidence

Every finding carries exactly one label:

| Label | Means | Example |
|---|---|---|
| `replayed` | the real code path, through the public API, gave the wrong answer | the restore test fails on head with the concrete values |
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
**Where:** pkg/migrate/restore.go:88 (head 1a2b3c4)
**What happens:** restoring 192.168.4.10:38222 after 192.168.4.10:38223 was recorded
gives 192.168.4.53; the contract requires 192.168.4.26 (its own entry).
**Why it matters:** the socket's traffic goes to another connection's replacement.
**Reproduce:** `prova run -- go test -v -run '^TestReviewSharedPeerIP$' ./pkg/migrate/`
**Fix direction:** key the lookup by peer IP and port.
```

Then the packet, in the head worktree under `review/`: the contract, the
model files, the replay tests, the run ids (model, explore, replay on head,
suite on head and base), seeds, and the comment payloads (next step). The
human gets the report and the path; nothing is committed.

## 7. Comments: dry run, then post only on approval

Anchor each finding to a line **the diff adds or changes**, on the new side,
at the head you reviewed. Write the payloads to `review/comments.json` and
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
