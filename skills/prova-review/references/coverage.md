# Coverage manifest and mutation families

Contents: [Manifest](#manifest) · [Mutation families](#mutation-families) ·
[When replay disagrees with the model](#when-replay-disagrees-with-the-model)

## Manifest

`review/coverage.md` in the packet. Build the rows from the code: the
component's exported API, its handlers and event kinds, every other writer
of the same state, and its startup and cleanup paths. Do not build them from
the model, or the model's blind spots vanish from the list.

Each row has exactly one status. The worked example
([../examples/snat.qnt](../examples/snat.qnt)):

| Surface | Kind | Status | Model or reason |
|---|---|---|---|
| `Gateway.Open(src)` | public action | modelled | `openPreserve` (head), `openFree` (fix) |
| `Gateway.Close(flow)` | public action | modelled | `close` |
| reply to `203.0.113.7:<port>` | event | modelled | `owners(port)`, `onePortOneFlow` |
| idle-flow sweeper | second writer, cleanup | gap | removes flows concurrently with `Open`; not modelled |
| table loaded at startup | initialization | excluded | the diff does not touch `Load`; agreed with the reviewer |
| all public ports in use | failure | gap | `Open` must fail without a mapping; not modelled |
| `Open` installs a rule, the rule install fails | partial failure, rollback | gap | the port must be freed; not modelled |
| flow closed and opened again | identity | modelled | `recreatedFlowCounterexampleTest` |

Rows are written before the model, from the code; statuses are filled
while modelling. A row with no status means the manifest is not done: do not
start the replay. Gap rows fail visibly: the report headline counts them
(`coverage: 4 modelled, 1 excluded, 3 gaps`), each is listed, and the review
cannot conclude "no blocking issues" while one remains. Findings on covered
rows are still reported.

## Mutation families

Apply each family to each modelled row. Each one becomes a negative control
(a model scenario and, when it fails, a replay test) or an exclusion with
its reason.

| Family | Try | In the example | Status there |
|---|---|---|---|
| stale or duplicate event | the same event twice; an event for an object already gone | `Open` of an open flow; `Close` of a closed one | modelled as preconditions of `openPreserve` and `close`; the replay test must show both are rejected with the table unchanged |
| out-of-order versions | an older version applied after a newer one | a late `Close` for a flow already reopened | gap: flows carry no version in the model |
| unrelated writer | another writer changes the state between read and write | the sweeper removes a flow during `Open` | gap: the sweeper is a gap row |
| recreated identity | an object deleted and created again with the same identity | close 10.0.0.5:40000, reopen it after another host took 40000 | modelled: `recreatedFlowCounterexampleTest` |
| outcome applied twice | a confirmation or retry applies the same result again | one reply delivered twice | excluded: delivering a reply does not change the table |
| skipped or pre-populated initialization | start from a non-empty state, or skip a setup step | a table loaded at startup already holds 40000 | excluded: `Load` is outside the diff (manifest row) |
| retry exhaustion | the retry limit reached, the resource exhausted | all public ports taken | gap: exhaustion is a gap row |
| cleanup after partial failure | the second of two steps fails | rule install fails after the port was taken | gap: rollback is a gap row |

The example's review therefore reports its findings with `coverage: 4
modelled, 1 excluded, 3 gaps` (the manifest rows) and does not approve the
change.

Negative controls must cover at least ordering, duplication,
initialization, failure cleanup and identity, or say which of them do not
apply and why.

## When replay disagrees with the model

Generated traces replayed through the public API compare every state field
after every step. Two outcomes are not findings of the change:

- **The implementation reaches a state the model cannot produce.** The
  model is missing an action, a writer or a value: a coverage gap. Add it to
  the manifest and the model, then replay again.
- **A field the model does not track decides a branch.** Add the field to
  the model with an invariant of its own.

Either way the review's confidence goes down until the model is revised,
never up.
