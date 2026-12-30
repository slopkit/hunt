#!/usr/bin/env bash
# `ctx.browser.playwright()` and `emulate`, Screens that are not compared, masks
# in shadow roots, and After hooks that fail. Needs agent-browser and Chrome.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
if ! command -v agent-browser >/dev/null; then
  echo "skip: agent-browser not on PATH"
  exit 0
fi
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/engine && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
hunt="$root/target/debug/hunt"
expect() { # expect <code> <pattern> <command...>
  local want=$1 pattern=$2; shift 2
  set +e; out=$("$@" 2>&1); code=$?; set -e
  [ "$code" = "$want" ] && grep -q -- "$pattern" <<<"$out" || { echo "$out"; echo "FAIL: exit $code, want $want and /$pattern/"; exit 1; }
}

# With --ci a new Snapshot would fail, so this also shows that there is none.
expect 0 "3 passed" "$hunt" -C examples/engine run --ci -t "not @broken"
[ ! -e examples/engine/features/__snapshots__ ] || { echo "FAIL: a Snapshot was written"; exit 1; }
echo "ok: Playwright in Hunt's tab, emulation, Screens without a Snapshot, masks in shadow roots"

expect 1 "After hook: the hook found something" "$hunt" -C examples/engine run -t @broken
picture=$(sed -n 's/.*the page when it failed: //p' <<<"$out")
[ -s "$picture" ] || { echo "$out"; echo "FAIL: no picture of the page"; exit 1; }
grep -q "2 scenarios: 0 passed, 2 failed" <<<"$out" || { echo "$out"; echo "FAIL: a Scenario without Steps passed"; exit 1; }
echo "ok: a failing After hook fails its Scenario, with Steps or without, and the page is kept"
