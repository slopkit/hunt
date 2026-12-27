#!/usr/bin/env bash
# Parallel workers, @controlled Scenarios running alone, and Cucumber Messages
# output validated against the official JSON schema and reference parser.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/runner && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
hunt=$root/target/debug/hunt
ex=examples/runner
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
export RUNNER_ACTIVE_DIR="$out/active"
# Output without the parts that change from run to run.
norm() { sed -E 's/\([0-9]+ ms\)//; /running at once/d'; }
maxseen() { grep -o 'running at once: [0-9]*' | awk '{print $4}' | sort -n | tail -1; }

echo "== sequential"
"$hunt" -C $ex run -t "not @broken" -j 1 >"$out/seq.txt"
[ "$(maxseen <"$out/seq.txt")" = 1 ] || { echo "FAIL: -j 1 ran Scenarios at once"; exit 1; }

echo "== parallel (-j 4)"
"$hunt" -C $ex run -t "not @broken" -j 4 >"$out/par.txt"
seen=$(maxseen <"$out/par.txt")
[ "$seen" -ge 2 ] || { echo "FAIL: -j 4 never ran two Scenarios at once"; cat "$out/par.txt"; exit 1; }
grep -q "Running 10 Scenarios on 4 workers" "$out/par.txt"
echo "ok: up to $seen Scenarios ran at once; the @controlled ones saw only themselves"
diff <(norm <"$out/seq.txt" | grep -v '^Running ') <(norm <"$out/par.txt" | grep -v '^Running ') \
  || { echo "FAIL: parallel output differs from sequential"; exit 1; }
echo "ok: output order and summary match the sequential run"

echo "== workers from hunt.toml"
mkdir "$out/cfg"
cat >"$out/cfg/hunt.toml" <<TOML
features = "$root/$ex/features"
steps = ["$root/$ex/steps/*.ts"]
host = "$root/$ex/node_modules/@slopkit/hunt/dist/host.js"
workers = 3
TOML
"$hunt" -C "$out/cfg" run -t "not @broken" >"$out/cfg.txt"
grep "on 3 workers" "$out/cfg.txt" >/dev/null
echo "ok: workers = 3"

echo "== a @controlled Scenario alone is enforced"
# Overlap would fail the Scenario; run only the controlled ones next to sleepers.
"$hunt" -C $ex run -t "@parallel" -j 6 >/dev/null

echo "== other runtimes"
for runtime in bun "deno run -A"; do
  command -v "${runtime%% *}" >/dev/null || { echo "skip: ${runtime%% *}"; continue; }
  echo "-- $runtime"
  "$hunt" -C $ex --runtime "$runtime" run -t "not @broken" -j 3 | tail -1
done

echo "== Cucumber Messages (--messages)"
set +e
"$hunt" -C $ex run -j 3 --messages "$out/run.ndjson" >"$out/run.txt"
code=$?
set -e
[ "$code" = 1 ] || { echo "FAIL: expected exit 1 from the @broken Scenarios, got $code"; exit 1; }
(cd $ex && node validate-messages.mjs "$out/run.ndjson")

echo "== Cucumber Messages (--format message, stdout, tag filter)"
set +e
"$hunt" -C $ex run --format message -t "@shapes or @broken" -j 2 >"$out/stdout.ndjson" 2>"$out/stderr.txt"
code=$?
set -e
[ "$code" = 1 ] || { echo "FAIL: expected exit 1, got $code"; exit 1; }
grep "scenarios:" "$out/stderr.txt" >/dev/null   # the human summary goes to stderr
(cd $ex && node validate-messages.mjs "$out/stdout.ndjson")
# Same Scenarios, same stream order and statuses with any number of workers.
"$hunt" -C $ex run --format message -t "@shapes or @broken" -j 1 2>/dev/null >"$out/seq.ndjson" || true
shape() { jq -r '(keys[0]) + " " + (.testStepFinished.testStepResult.status // "") + (.pickle.name // "")' <"$1" | md5sum; }
[ "$(shape "$out/stdout.ndjson")" = "$(shape "$out/seq.ndjson")" ] || { echo "FAIL: stream differs between -j 2 and -j 1"; exit 1; }
echo "ok: the stream has the same order and statuses with any number of workers"
