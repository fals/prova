# 0042: An oracle must show its checks

Status: Accepted (2026-12-16). Amends [0020](0020-oracle-evidence-and-stalls.md) §1 and [0015](0015-spec-first-experiments.md) (what makes an oracle hold).

## Context

0020 made the candidate's oracle pass every test the baseline's oracle
passed. When the baseline's oracle showed no individual test, the
comparison still went ahead and could ACCEPT, with the note `holds on both
arms by exit code only`. A note is easy to miss, and that is not what a
correctness claim needs. An exit code of 0 from an oracle that shows no
check cannot tell "checked and held" from "checked nothing": a wrapper that
selects no test, a renamed test, or a `TestMain` that skips everything all
exit 0.

Issue #181 (contract-driven review) found the same gap from the other side:
an optimization experiment must not report success unless its oracle
actually ran the selected checks on both arms.

## Decision

1. **An oracle holds only when it exited 0 and prova saw at least one test
   pass in its output.** prova reads the output with its recognizers (go
   test -v, pytest -v, libtest, nextest, Vitest, JUnit-style runners, TAP
   lines `ok 1 - name`).
2. **The baseline's oracle shows no test: the comparison ends without a
   verdict**, before any trial, like a baseline that violates the
   specification. The reason says why and how to fix it: run the oracle
   verbosely, or print one TAP line per check.
3. The candidate's rule is unchanged: it must pass every test the
   baseline's oracle passed (0020 §1). A candidate whose oracle shows no
   test therefore fails that rule and is rejected unmeasured.
4. `holds on both arms by exit code only` is gone. A verdict under an
   oracle always says how many tests passed on each arm.
5. **A revalidation whose baseline oracle shows no passing test withdraws
   the accept it re-checks** (as a void comparison does): an accept that
   cannot be re-checked does not stay the best on an exit code.
6. An experiment with `--spec` and no `--oracle` is unchanged: it claims
   only that the frozen files are unchanged, not that the specification
   holds.

## Consequences

- Proof checkers and custom drivers (`lake build`, a diff against a
  reference table) must print a TAP line per check, or one for the whole
  check (`ok 1 - CountPrimes matches the reference for n < 3000`). The
  prova-spec and prova-experiment skills say so.
- An experiment registered with a silent oracle under 0.4.x now ends
  without a verdict on its next comparison; its reason names the fix.
- Only skipped tests (TAP `# SKIP`, go `--- SKIP`) count as no passing
  test.
- This rule makes a silent oracle visible; it does not make an oracle
  honest. An oracle that prints a fixed `ok 1 - x` whatever it checked holds,
  and a candidate can print the same names while skipping the checks (0020
  §1 compares names). Keeping the oracle's code out of the candidate's reach
  is the prova-spec skill's job, not this rule's.
- `spec/experiment.qnt` needs no new state: "holds" in `checkSpec` now
  means exit 0 with at least one test seen, and a baseline that does not
  hold already decides nothing (`violatingBaselineDecidesNothing`).
