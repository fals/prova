#!/usr/bin/env bash
# Example specifications shipped in skills must stay valid. Run by
# scripts/ci.sh and by the spec job in .github/workflows/ci.yml.
set -euo pipefail
cd "$(dirname "$0")/../skills"
for f in prova-spec/examples/*.qnt prova-review/examples/*.qnt; do
  quint typecheck "$f"
  quint test "$f" >/dev/null
done
quint run prova-spec/examples/ipam.qnt --invariant safety --max-steps 20 --max-samples 5000 | grep -q "No violation"
# prova-review: the fixed lookup holds, and the change as written is still caught.
m=prova-review/examples/migration.qnt
quint run "$m" --step stepFixed --invariant ownReplacement --max-steps 10 --max-samples 1000 | grep -q "No violation"
if out=$(quint run "$m" --invariant ownReplacement --max-steps 10 --max-samples 1000 2>&1); then
  echo "$m: expected a violation of ownReplacement" >&2; exit 1
fi
grep -q '^\[violation\]' <<<"$out" || { echo "$out" >&2; exit 1; }
