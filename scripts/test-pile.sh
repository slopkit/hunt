#!/usr/bin/env bash
# templates/pile.sh, the script of the Pile Checks in .pile/shared/hunt.toml,
# with the variables of a Check and a local `hunt serve`: a Thread that fails,
# one that passes, the default branch, and a file server that stands for Pile's
# packages. Needs jq, python3, git, curl and a browser.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for t in jq python3 git curl; do command -v "$t" >/dev/null || { echo "skip: $t not found"; exit 0; }; done
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/hosted && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
scripts/bundle-assets.sh
hunt="$root/target/debug/hunt"
work="$(mktemp -d)"
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$work"; }
trap cleanup EXIT
fail() { echo "FAIL: $*"; exit 1; }
ok() { echo "ok: $*"; }

token="s3cret-token-for-shop"
"$hunt" serve --listen 127.0.0.1:0 --data "$work/data" --project "shop=$token" >"$work/server.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do grep -q listening "$work/server.log" && break; sleep 0.1; done
url="$(sed -n 's/.*listening on \(http[^ ]*\).*/\1/p' "$work/server.log")"
[ -n "$url" ] || { cat "$work/server.log"; fail "the server did not start"; }

# The product: examples/hosted with a Baseline that the service has.
repo="$work/product"
mkdir -p "$repo/src" && cd "$repo"
git init -q -b main . && git config user.email t@t && git config user.name t && git config commit.gpgsign false
cp -r "$root"/examples/hosted/{features,steps,package.json,hunt.toml} .
rm -rf features/__snapshots__
ln -s "$root/examples/hosted/node_modules" node_modules
printf 'node_modules\n.hunt\nhunt-page\n' >.gitignore
sed -i 's/^  Scenario: Signing up/  @smoke\n  Scenario: Signing up/' features/signup.feature
echo "export const pricing = 1;" >src/pricing.ts
cp hunt.toml "$work/hunt.toml"
printf '\n[server]\nurl = "%s"\nproject = "shop"\n' "$url" >>hunt.toml
HUNT_TOKEN="$token" "$hunt" run >/dev/null
cp "$work/hunt.toml" hunt.toml
git add -A && git commit -qm main
base="$(git rev-parse HEAD)"

# check <thread|main> [NAME=value ...], with nothing of the CI this may run in
check() {
  local what=$1; shift
  rm -rf "$repo/hunt-page" "$repo/.hunt"
  set +e
  out="$(cd "$repo" && env -i HOME="$HOME" PATH="$root/target/debug:$PATH" XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-}" \
    DO_NOT_TRACK=1 CI=true PILE=true PILE_URL="${pile:-http://127.0.0.1:9}" PILE_ORG=acme PILE_TOKEN=run-token \
    PILE_COMMIT="$(git rev-parse HEAD)" PILE_DEFAULT_BRANCH=main HUNT_CI_WORKERS=2 HUNT_CI_SETUP=true \
    ${AGENT_BROWSER_EXECUTABLE_PATH:+AGENT_BROWSER_EXECUTABLE_PATH="$AGENT_BROWSER_EXECUTABLE_PATH"} \
    "$@" bash "$root/templates/pile.sh" "$what" 2>&1)"
  code=$?
  set -e
  git -C "$repo" checkout -q -- hunt.toml
}
expect() { # expect <code> <pattern> <description>
  [ "$code" = "$1" ] || { echo "$out"; fail "$3: exit $code, want $1"; }
  grep -q -- "$2" <<<"$out" || { echo "$out"; fail "$3: no /$2/"; }
  ok "$3"
}
server=("HUNT_CI_SERVER_URL=$url" HUNT_CI_SERVER_PROJECT=shop "HUNT_TOKEN=$token")

check main PILE_BRANCH=main HUNT_CI_ENVIRONMENT=staging "${server[@]}"
expect 0 "Run: $url/p/shop/runs/" "main: the whole suite, uploaded"
[ -s "$repo/hunt-page/hunt-2-passed.html" ] || fail "a page that says 2 passed in its name"
grep -q "against staging" "$repo/hunt-page/hunt-2-passed.html" || fail "the page names the Environment"
[ -z "$(find "$repo/hunt-page" -name '*.png')" ] || fail "no picture of what passed"
ok "main: hunt-2-passed.html"

git -C "$repo" checkout -q -b thread/prices
sed -i 's/<h1>Pricing/<h1>Prices/' "$repo/steps/app.ts"
git -C "$repo" commit -qam "Rename"
check thread PILE_BRANCH=thread/prices "PILE_BASE=$base" "${server[@]}"
expect 1 "1 of 2 failed" "Thread: the suite's failure is the Check's"
page="$repo/hunt-page/hunt-1-of-2-failed.html"
[ -s "$page" ] || { ls "$repo/hunt-page"; fail "a page that says 1 of 2 failed in its name"; }
run_url="$(sed -n 's/^Run: //p' <<<"$out")"
[ -n "$run_url" ] && grep -q "$run_url" "$page" || fail "the page has the address of the run"
grep -q "thread/prices at $(git -C "$repo" rev-parse --short=12 HEAD)" "$page" || fail "the page has Pile's branch and commit"
grep -q 'src="data:image/png' "$page" || fail "the picture is in the page"
[ -s "$repo/hunt-page/the-pricing-page-pricing.png" ] || { ls "$repo/hunt-page"; fail "the picture of the failed Scenario"; }
ok "Thread: page with address, branch, commit and picture, and the picture as a file"
curl -sSf -H "Authorization: Bearer $token" "$run_url" | grep -q "thread/prices" || fail "the service has Pile's branch"
ok "Thread: the run at the service is on Pile's branch"

# Without a service, and only what the change can affect.
git -C "$repo" checkout -q -b thread/words "$base"
echo "words" >"$repo/README.md"
git -C "$repo" add -A && git -C "$repo" commit -qm "Words"
sed -i 's/screen: string) => {/screen: string) => { return;/; s/state: string) => {/state: string) => { return;/' "$repo/steps/app.ts"
check thread PILE_BRANCH=thread/words "PILE_BASE=$base"
git -C "$repo" checkout -q -- steps
expect 0 "selected: 1 of 2 Scenarios" "Thread: a README change runs @smoke only"
[ -s "$repo/hunt-page/hunt-1-passed.html" ] || { ls "$repo/hunt-page"; fail "a page without a service and without Screens"; }
ok "Thread: a page also without a service and without Screens"
check thread PILE_BRANCH=thread/words "PILE_BASE=$base" "HUNT_CI_SMOKE_TAGS=@none"
expect 0 "nothing selected" "Thread: nothing to run is no failure"
[ ! -e "$repo/hunt-page" ] || fail "no page when nothing ran"

# The release comes from Pile's packages when no `hunt` is there.
mkdir -p "$work/pkg/pkg/acme/files/hunt/9.9.9"
printf '#!/bin/sh\nexec "%s" "$@"\n' "$hunt" >"$work/pkg/pkg/acme/files/hunt/9.9.9/hunt-linux-amd64"
python3 -I - "$work/pkg" >"$work/port" 2>/dev/null <<'PY' &
import functools, http.server, sys
class H(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.headers.get("Authorization") != "Bearer run-token": return self.send_error(404)
        super().do_GET()
s = http.server.HTTPServer(("127.0.0.1", 0), functools.partial(H, directory=sys.argv[1]))
print(s.server_port, flush=True); s.serve_forever()
PY
pids+=($!)
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
pile="http://127.0.0.1:$(cat "$work/port")"
bare="$(tr : '\n' <<<"$PATH" | while read -r d; do [ -x "$d/hunt" ] || printf '%s:' "$d"; done)"
check thread PATH="${bare%:}" PILE_BRANCH=thread/words "PILE_BASE=$base" HUNT_CI_USED=9.9.9 HUNT_CI_SMOKE_TAGS=@none
expect 0 "^hunt [0-9]" "the release of Pile's packages, with the run's token"
check thread PATH="${bare%:}" HUNT_CI_USED=9.9.8
expect 1 "no Hunt release 9.9.8 in acme" "a release that is missing is said"
echo "pile: all checks passed"
