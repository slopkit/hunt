#!/usr/bin/env bash
# The Playwright Browser Adapter: the browser example and the hosted example's
# Screens, on every engine, then a Clock Shift. Needs Playwright's browsers:
#   export PLAYWRIGHT_BROWSERS_PATH="$(nix build --no-link --print-out-paths nixpkgs#playwright-driver.browsers)"
#   export PLAYWRIGHT_VERSION="$(nix eval --raw nixpkgs#playwright-driver.version)"
# or `npx playwright install` and a PLAYWRIGHT_VERSION of your choice.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
if [ -z "${PLAYWRIGHT_VERSION:-}" ]; then
  echo "skip: PLAYWRIGHT_VERSION is not set"
  exit 0
fi
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
cargo build -q
hunt="$root/target/debug/hunt"
work="$(mktemp -d)"
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$work"; }
trap cleanup EXIT
fail() { echo "$out"; echo "FAIL: $*"; exit 1; }

# A project with its own Playwright and axe-core, as a product would have it.
mkdir "$work/deps"
(cd "$work/deps" && npm init -y >/dev/null &&
  PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm install --no-audit --no-fund \
    "playwright@$PLAYWRIGHT_VERSION" axe-core@4 "$root/packages/hunt" >/dev/null 2>&1)
project() { # project <dir> <example> <engine>
  mkdir -p "$1"
  cp -r "examples/$2/features" "examples/$2/steps" "examples/$2/package.json" "$1/"
  rm -rf "$1/features/__snapshots__"
  ln -s "$work/deps/node_modules" "$1/node_modules"
  printf '%s\n\n[browser]\nadapter = "playwright"\nengine = "%s"\n' "$(cat "examples/$2/hunt.toml")" "$3" >"$1/hunt.toml"
}
expect() { # expect <code> <pattern> <command...>
  local want=$1 pattern=$2; shift 2
  set +e; out=$("$@" 2>&1); code=$?; set -e
  [ "$code" = "$want" ] || fail "$* exited $code, want $want"
  grep -q -- "$pattern" <<<"$out" || fail "$*: no /$pattern/"
}

for engine in ${PLAYWRIGHT_ENGINES:-chromium firefox webkit}; do
  project "$work/browser-$engine" browser "$engine"
  expect 0 "2 passed" "$hunt" -C "$work/browser-$engine" run
  expect 0 "1 matched" "$hunt" -C "$work/browser-$engine" run --ci
  echo "ok: $engine: every browser call, trace headers, a Screen"

  project "$work/hosted-$engine" hosted "$engine"
  expect 0 "3 written" "$hunt" -C "$work/hosted-$engine" run
  expect 0 "3 matched" "$hunt" -C "$work/hosted-$engine" run --workers 2
  expect 1 "% of pixels (diff:" env HOSTED_ACCENT="#cc2222" "$hunt" -C "$work/hosted-$engine" run
  [ -n "$(find "$work/hosted-$engine/.hunt/runs" -name '*.diff.png' -size +0)" ] || fail "$engine: no diff image"
  echo "ok: $engine: Screens match, a changed one fails with a diff"

  # A product-provided Clock Driver stands in for Jetlag.
  project "$work/clock-$engine" clock "$engine"
  sed -i 's/\["jetlag", "product", "browser"\]/["product", "browser"]/; /And the server.s clock is 16/d' "$work/clock-$engine"/steps/*.ts "$work/clock-$engine"/features/*.feature
  port=$((20000 + RANDOM % 20000))
  node -e 'require("node:http").createServer((q, r) => { r.setHeader("content-type", "text/html"); r.end("<p>page</p>"); }).listen(+process.argv[1], "127.0.0.1")' "$port" &
  pids+=($!)
  for _ in $(seq 50); do curl -sf "http://127.0.0.1:$port" >/dev/null && break; sleep 0.1; done
  expect 0 "2 passed" env CLOCK_SERVER_URL="http://127.0.0.1:$port" "$hunt" -C "$work/clock-$engine" run --tags @browser
  echo "ok: $engine: the browser's clock shifts, advances and freezes"
done

rm "$work/deps/node_modules/playwright" -rf
rm -rf "$work/deps/node_modules/playwright-core"
expect 1 "npm install -D playwright" "$hunt" -C "$work/browser-${engine}" run
echo "ok: a project without Playwright is told how to add it"
