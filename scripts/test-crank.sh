#!/usr/bin/env bash
# crank/, the step that plays Scenarios in a Crank Workflow, with a local
# `hunt serve`: a change that fails, one that affects nothing, and the whole
# suite. Needs crank, jq, git, curl, Node and a browser. @slopkit/cram is taken
# from cram's clone beside this one, or from CRAM_PACKAGE.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for t in crank jq git curl node; do command -v "$t" >/dev/null || { echo "skip: $t not found"; exit 0; }; done
cram="${CRAM_PACKAGE:-$root/../cram/crank}"
[ -f "$cram/jsr.json" ] || { echo "skip: no @slopkit/cram in $cram"; exit 0; }
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/hosted && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
scripts/bundle-assets.sh
export PATH="$root/target/debug:$PATH" DO_NOT_TRACK=1
work="$(mktemp -d)"
server=""
cleanup() { [ -z "$server" ] || kill "$server" 2>/dev/null || true; rm -rf "$work"; }
trap cleanup EXIT
ok() { echo "ok: $*"; }

export HUNT_TOKEN="s3cret-token-for-shop"
hunt serve --listen 127.0.0.1:0 --data "$work/data" --project "shop=$HUNT_TOKEN" >"$work/server.log" 2>&1 &
server=$!
for _ in $(seq 50); do grep -q listening "$work/server.log" && break; sleep 0.1; done
url="$(sed -n 's/.*listening on \(http[^ ]*\).*/\1/p' "$work/server.log")"
[ -n "$url" ] || { cat "$work/server.log"; echo "FAIL: the server did not start"; exit 1; }

# The product: examples/hosted with a Baseline that the service has.
repo="$work/product"
mkdir -p "$repo/src" "$repo/.crank" && cd "$repo"
git init -q -b main . && git config user.email t@t && git config user.name t && git config commit.gpgsign false
cp -r "$root"/examples/hosted/{features,steps,package.json,hunt.toml} .
rm -rf features/__snapshots__
ln -s "$root/examples/hosted/node_modules" node_modules
printf 'node_modules\n.hunt\nstate.db*\n' >.gitignore
sed -i 's/^  Scenario: Signing up/  @smoke\n  Scenario: Signing up/' features/signup.feature
echo "export const pricing = 1;" >src/pricing.ts
printf '\n[server]\nurl = "%s"\nproject = "shop"\n' "$url" >>hunt.toml
crank pack "$root/crank" "$cram" --out "$work/registry"
cat >.crank/crank.json <<JSON
{ "registries": { "@slopkit": "$work/registry" }, "imports": { "@slopkit/hunt": "jsr:@slopkit/hunt@^0.2.0" }, "secrets": { "HUNT_TOKEN": "any code" } }
JSON
cat >.crank/main.ts <<'TS'
import { workflow } from "@slopkit/crank";
import { scenarios } from "@slopkit/hunt";
import { secrets } from "./org.ts";

const kept = { env: [secrets.HUNT_TOKEN] } as const;
export const all = workflow("All").step({ play: scenarios({ workers: 2, environment: "staging" }, kept) });
export const change = workflow("Change").step({ play: scenarios({ workers: 2, affected: true }, kept) });
export const nothing = workflow("Nothing").step({ play: scenarios({ affected: true, always: "@none" }) });
export const nightly = workflow("Nightly").step({ play: scenarios({ map: true }, kept) });
export const served = workflow("Served").step({ play: scenarios({ serve: "./serve.sh", tags: "@smoke" }) });
export const loose = workflow("Loose").step({ play: scenarios({ strict: false, tags: "not @smoke" }) });
TS
printf '#!/bin/sh\necho "the product starts"\nHUNT_SERVED=yes "$@"\nset -- $?\necho "the product ends"\nexit "$1"\n' >serve.sh
chmod +x serve.sh
crank sync
crank check
HUNT_TOKEN="$HUNT_TOKEN" hunt run >/dev/null
git add -A && git commit -qm main
PILE_BASE="$(git rev-parse HEAD)"
export PILE_BASE

# plays <workflow> <pattern in what it shows or says> <result as JSON, or `no`> <description>
plays() {
  out="$(crank run "main.$1" 2>&1)" || true
  last="$(crank status --json | jq -c '.attempts[-1]')"
  got="$(jq -c 'if .state == "passed" then .out else "no" end' <<<"$last" | tr -d '"')"
  [ "$got" = "$(tr -d '"' <<<"$3")" ] || { echo "$out"; echo "$last"; echo "FAIL: $4: $got, want $3"; exit 1; }
  { echo "$out"; crank log play; } >"$work/said"
  grep -q -- "$2" "$work/said" || { cat "$work/said"; echo "FAIL: $4: no /$2/"; exit 1; }
  ok "$4"
}

plays all "$url/p/shop/runs/" '{"passed":2,"failed":0}' "the whole suite, uploaded"
ls "$work"/data/projects/shop/runs/*/messages.ndjson >/dev/null 2>&1 || { echo "FAIL: the run at the Hosted Service has no results of Scenarios"; exit 1; }
ok "the results of the Scenarios are there too"
sed -i 's/<h1>Pricing/<h1>Prices/' steps/app.ts
git commit -qam Rename
plays change "1 of 2 Scenarios failed" no "a change that breaks a Screen"
grep -q "What failed" "$work/said" && [ -s .hunt/page/hunt-1-of-2-failed.html ] || { cat "$work/said"; echo "FAIL: a page of what failed"; exit 1; }
ok "a page of what failed"
plays loose "Scenarios" '{"passed":0,"failed":1}' "a judge can take a suite that failed"
git reset -q --hard "$PILE_BASE"
echo words >README.md && git add -A && git commit -qm Words
plays change "1 of 2 Scenarios: 1 always" '{"passed":1,"failed":0}' "words play only @smoke"
plays nothing "0 of 2" '{"passed":0,"failed":0}' "nothing to play is no failure"
printf '[{"commit":"%s","tests":[{"name":"Sign-up › Signing up lands on the welcome Screen","status":"pass"}]}]' "$(git rev-parse HEAD)" >"$work/earlier.json"
export CRANK_EARLIER="$work/earlier.json"
echo more >>README.md && git commit -qam "More words"
plays change "1 passed before, and nothing they use changed since" '{"passed":0,"failed":0}' "a Scenario that passed is not played again"
unset CRANK_EARLIER
plays served "Scenarios" '{"passed":1,"failed":0}' "a product that is started around the run"
plays nightly "Scenarios" '{"passed":2,"failed":0}' "a run with a map"
grep -l '"has_map": *true' "$work"/data/projects/shop/runs/*/run.json >/dev/null || { echo "FAIL: the map is not at the Hosted Service"; exit 1; }
ok "the map is at the Hosted Service"
echo "crank: all checks passed"
