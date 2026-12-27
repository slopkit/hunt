#!/usr/bin/env bash
# Explorations: inline Steps against the same Step definitions, nothing
# recorded, promotable into a Scenario. On every runtime on PATH.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/explore && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
hunt=$root/target/debug/hunt
ex=examples/explore
saved=$ex/features/promoted.feature
steps=$ex/steps/explore.ts
cp "$steps" "$steps.orig"
trap 'mv "$steps.orig" "$steps"; rm -f "$saved"; rm -rf "$ex/features/__snapshots__"' EXIT
rm -f "$saved"

# expect <exit code> <grep pattern> <command...>
expect() {
  local want=$1 pattern=$2; shift 2
  set +e; out=$("$@" 2>&1); code=$?; set -e
  if [ "$code" != "$want" ] || ! grep -q -- "$pattern" <<<"$out"; then
    echo "FAIL: $* exited $code, want $want and /$pattern/"; echo "$out"; exit 1
  fi
  echo "ok: $pattern"
}

for runtime in node bun "deno run -A"; do
  command -v "${runtime%% *}" >/dev/null || { echo "skip: ${runtime%% *}"; continue; }
  echo "== $runtime"
  explore() { "$hunt" -C $ex --runtime "$runtime" explore "$@"; }

  expect 0 'Then the sum is 42' explore 'Given an Account "Grace"' 'When I add 40 and 2' 'Then the sum is 42'
  grep -q -- '→ 42' <<<"$out"            # a Step's return value is shown
  grep -q '"name": "Grace"' <<<"$out"
  grep -q 'exploring' <<<"$out"          # Before hooks see the @exploration tag

  # Steps on stdin, with a table, a doc string and a line without a keyword.
  stdin_steps() {
    printf '%s\n' 'Given an Account "Linus"' 'When I list the items:' '  | item |' '  | tea  |' '  | cake |' \
      'And I read the note:' '  """' '  hello' '  """' 'I snapshot the Account'
  }
  expect 0 '"HELLO"' bash -c "$(declare -f stdin_steps); stdin_steps | $hunt -C $ex --runtime '$runtime' explore"
  grep -q '"cake"' <<<"$out"
  grep -q '2 unrecorded' <<<"$out"
  [ ! -e $ex/features/__snapshots__ ] && [ ! -e $ex/__snapshots__ ] || { echo "FAIL: an Exploration wrote a Snapshot file"; exit 1; }
  cmp -s "$steps" "$steps.orig" || { echo "FAIL: an Exploration wrote an inline Snapshot"; exit 1; }
  echo "ok: no Snapshot was written"

  expect 1 'boom' explore 'Given an Account "Ada"' 'When I explode' 'Then the sum is 1'
  grep -q -- '- Then the sum is 1' <<<"$out"       # the Step after a failure is skipped
  expect 1 'no Step definition matches' explore 'When nobody defined this'
  expect 2 'no Steps given' explore ' '
done

echo "== --json, --save"
expect 0 '"status":"passed"' "$hunt" -C $ex explore --json 'Given an Account "Ada"' 'When I add 1 and 2' 'Then the sum is 3'
expect 0 'saved the Steps' "$hunt" -C $ex explore --name "Promoted" --save "$saved" 'Given an Account "Ada"' 'When I add 1 and 2' 'Then the sum is 3'
expect 2 'exists' "$hunt" -C $ex explore --save "$saved" 'Given an Account "Ada"'
expect 0 '2 scenarios: 2 passed' "$hunt" -C $ex run   # the promoted Scenario is a Scenario now
grep -q 'Promoted › Promoted' <<<"$out"

if command -v agent-browser >/dev/null; then
  echo "== browser"
  expect 0 '"Hi there"' "$hunt" -C $ex explore 'When I read the heading of "<h1>Hi there</h1>"'
else
  echo "skip: agent-browser not on PATH"
fi
