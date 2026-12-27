#!/usr/bin/env bash
# Runs examples/snapshots through the Snapshot lifecycle: written, matched,
# mismatch, accepted with -u, then --ci.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/snapshots && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
ex=examples/snapshots
snap=$ex/features/__snapshots__/account.feature.snap
steps=$ex/steps/account.ts
# Inline Snapshots are written into the Step file: put it back afterwards.
cp "$steps" "$steps.orig"
trap 'mv "$steps.orig" "$steps"' EXIT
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
expect 0 "Snapshots: 3 written" --
grep -q '"id": "\[hidden\]"' "$snap"
grep -q '^      "plan": "trial",$' "$steps"
expect 0 "Snapshots: 3 matched" --
SNAPSHOT_PLAN=paid expect 1 '+   "plan": "paid"' --
SNAPSHOT_PLAN=paid expect 0 "Snapshots: 3 updated" -- -u
grep -q '^      "plan": "paid",$' "$steps"
SNAPSHOT_PLAN=paid expect 0 "Snapshots: 3 matched" -- --ci
grep -q "Screens: 1 reached" <<<"$out"
cat "$snap"
sed -n '/inline Snapshot",/,$p' "$steps"
