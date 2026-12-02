#!/usr/bin/env bash
# Runs examples/snapshots through the Snapshot lifecycle: written, matched,
# mismatch, accepted with -u, then --ci.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npx tsc -p .)
(cd examples/snapshots && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
ex=examples/snapshots
snap=$ex/features/__snapshots__/account.feature.snap
rm -rf "$ex/features/__snapshots__"
hunt() { ./target/debug/hunt -C "$ex" run "$@"; }
expect() { # expect <exit code> <grep pattern> -- args
  local want=$1 pattern=$2; shift 3
  set +e; out=$(hunt "$@" 2>&1); code=$?; set -e
  if [ "$code" != "$want" ] || ! grep -q -- "$pattern" <<<"$out"; then
    echo "FAIL: hunt run $* exited $code, want $want and /$pattern/"; echo "$out"; exit 1
  fi
  echo "ok: hunt run $* → $pattern"
}
expect 1 "not in the Baseline" -- --ci
expect 0 "Snapshots: 2 written" --
grep -q '"id": "\[hidden\]"' "$snap"
expect 0 "Snapshots: 2 matched" --
SNAPSHOT_PLAN=paid expect 1 '+   "plan": "paid"' --
SNAPSHOT_PLAN=paid expect 0 "Snapshots: 2 updated" -- -u
SNAPSHOT_PLAN=paid expect 0 "Snapshots: 2 matched" -- --ci
grep -q "Screens: 1 reached" <<<"$out"
cat "$snap"
