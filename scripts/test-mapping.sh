#!/usr/bin/env bash
# A Mapping Run with the browser's code and a Sensor's, and `hunt select` from
# its map.json: changed functions, style rules, Steps, new files, a base that
# moved on, and results of earlier runs. Needs agent-browser and Chrome.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for t in agent-browser jq; do command -v "$t" >/dev/null || { echo "skip: $t not on PATH"; exit 0; }; done
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
cargo build -q
hunt="$root/target/debug/hunt"
work="$(mktemp -d)"
[ -n "${KEEP:-}" ] || trap 'rm -rf "$work"' EXIT
cp -r examples/mapping "$work/shop"
cd "$work/shop"
rm -rf node_modules .hunt package-lock.json
mkdir -p node_modules/@slopkit
ln -s "$root/packages/hunt" node_modules/@slopkit/hunt
printf 'node_modules\n.hunt\n' > .gitignore
git init -q -b main . && git config user.email t@t && git config user.name t && git config commit.gpgsign false
git add -A && git commit -qm "the shop"
unset STALKER_ENDPOINT CRANK_EARLIER

fail() { echo "FAIL: $*"; exit 1; }
"$hunt" run --map > "$work/run.log" 2>&1 || { cat "$work/run.log"; fail "the Mapping Run"; }
map="$(ls -d .hunt/runs/*/)map.json"
ran() { # ran <Scenario> <service> <file>: names of the functions
  jq -r --arg s "$1" --arg v "$2" --arg f "$3" '[.scenarios[] | select(.name == $s) | .steps[].coverage[$v][$f] // empty | .functions[].name] | unique | join(" ")' "$map"
}
is() { [ "$1" = "$2" ] || { cat "$work/run.log"; fail "$3: got '$1', want '$2'"; }; echo "ok: $3"; }
is "$(ran "Looking at a product" browser site/shop.js)" "look" "the functions that a Scenario ran"
is "$(ran "Buying leaves the page" browser site/shop.js)" "buy rememberOrder" "what ran right before the page was left"
is "$(ran "The server says hello" shop server/greeting.ts)" "greeting" "what a Sensor sent, by its path in the repository"
is "$(jq -r '.commit' "$map")" "$(git rev-parse HEAD)" "the commit"
is "$(jq -r '[.scenarios[].steps[].coverage.browser["site/lamp.svg"] // empty] | length' "$map")" 3 "a picture"

mkdir -p .hunt && cp "$map" .hunt/index.json
chosen() { # chosen <description> <want> [hunt select args...]: names of the Scenarios, after the change in the checkout
  local what=$1 want=$2; shift 2
  git add -A && git commit -qm "$what"
  "$hunt" select --diff "main...HEAD" --shared-ratio 1 --json "$@" > "$work/said.json" 2> "$work/said.log" || { cat "$work/said.log"; fail "$what"; }
  local got; got="$("$hunt" list --json | jq -r --slurpfile d "$work/said.json" '[.[] | select(.id as $i | $d[0].selected | index($i)) | .name | split(" ")[0]] | join(" ")')"
  [ "$got" = "$want" ] || { cat "$work/said.log"; fail "$what: got '$got', want '$want'"; }
  echo "ok: $what"
}
begin() { git checkout -q -B change "${1:-main}"; }

begin; sed -i 's/A lamp"/A lamp "/' site/shop.js
chosen "a changed function" "Looking"
begin; sed -i 's/return 0/return 1/' site/shop.js
chosen "a function that nothing runs" ""
begin; sed -i 's/color: blue/color: navy/' site/shop.css
chosen "a changed style rule" "Buying"
begin; printf '\n.fresh {\n  color: pink;\n}\n' >> site/shop.css
chosen "a style rule for a new class" ""
begin; printf '\np {\n  color: pink;\n}\n' >> site/shop.css
chosen "a style rule for what is there" "Looking Buying The"
begin; sed -i 's/Hello from/Hi from/' server/greeting.ts
chosen "a function of the server" "The"
begin; echo 'export const more = 1;' > site/more.js; sed -i 's/^  rememberOrder();/  import(".\/more.js");\n  rememberOrder();/' site/shop.js
chosen "a new file, where it is used" "Buying"
begin; echo 'export const more = 1;' > site/more.js
chosen "a new file that nobody names" "Looking Buying The"
begin; sed -i 's/click({ role: "button", name })/click({ role: "button", name: name })/' steps/shop.ts
chosen "a Step that all use" "Looking Buying The"
begin; printf '\nThen("nothing", () => {\n  // Not yet.\n});\n' >> steps/shop.ts
chosen "a new Step" ""
begin; sed -i 's/server?.close();/server?.close( );/' steps/shop.ts
chosen "a hook" "Looking Buying The"

# main moves on: lines of the same file shift, and the map is of the commit before.
git checkout -q main
sed -i '1i // One more line.\n// And another.' site/shop.js
git commit -qam "main moves on"
begin; sed -i 's/A lamp"/A lamp "/' site/shop.js
chosen "a function that main has moved" "Looking"

# Results of earlier pushes.
begin; sed -i 's/A lamp"/A lamp "/; s/= "lamp"/= "Lamp"/' site/shop.js
chosen "two functions" "Looking Buying"
first="$(git rev-parse HEAD)"
sed -i 's/= "Lamp"/= "LAMP"/' site/shop.js
git commit -qam "one of them again"
earlier() { printf '[{"commit":"%s","tests":[%s]}]' "$first" "$1" > "$work/earlier.json"; }
earlier '{"name":"Shop › Looking at a product","status":"pass"},{"name":"Shop › Buying leaves the page","status":"pass"}'
echo >> README.md
chosen "what passed and was not touched since stays" "Buying" --earlier "$work/earlier.json"
[ "$(jq -c '[.asked, .still]' "$work/said.json")" = '[2,["Shop › Looking at a product"]]' ] || fail "the answer names it"
earlier '{"name":"Shop › Looking at a product","status":"fail"},{"name":"Shop › Buying leaves the page","status":"pass"}'
echo >> README.md
chosen "what failed plays again" "Looking Buying" --earlier "$work/earlier.json"
