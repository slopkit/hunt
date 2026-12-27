#!/usr/bin/env bash
# Runs examples/clock against a real `jetlag run --listen` on every runtime.
# JETLAG_DIR defaults to the jetlag worktree next to this repo in the pot stack.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
jetlag_dir="${JETLAG_DIR:-$root/../jetlag}"
if [ ! -f "$jetlag_dir/go.mod" ] || ! command -v go >/dev/null; then
  echo "skip: no Jetlag checkout at $jetlag_dir or no go (set JETLAG_DIR)"
  exit 0
fi
state="$(mktemp -d)"
jetlag_pid=""
trap '[ -n "$jetlag_pid" ] && kill "$jetlag_pid" 2>/dev/null; rm -rf "$state"' EXIT
(cd "$jetlag_dir" && go build -o "$state/jetlag" ./cmd/jetlag)
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/clock && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q

# A server that reports its own wall clock, on a shiftable clock.
"$state/jetlag" run --listen 127.0.0.1:17431 -- node -e '
  require("node:http").createServer((req, res) => {
    res.setHeader("content-type", req.headers.accept?.includes("text/html") ? "text/html" : "application/json");
    res.end(JSON.stringify({ now: Date.now() }));
  }).listen(17430, "127.0.0.1")
' >"$state/jetlag.log" 2>&1 &
jetlag_pid=$!
for _ in $(seq 50); do curl -sf http://127.0.0.1:17430 >/dev/null && break; sleep 0.1; done

export HUNT_JETLAG_URLS=http://127.0.0.1:17431 CLOCK_SERVER_URL=http://127.0.0.1:17430
tags=()
command -v agent-browser >/dev/null || { echo "skip: @browser, agent-browser not on PATH"; tags=(--tags "not @browser"); }
for runtime in node bun "deno run -A"; do
  command -v "${runtime%% *}" >/dev/null || { echo "skip: ${runtime%% *}"; continue; }
  echo "== $runtime"
  ./target/debug/hunt -C examples/clock --runtime "$runtime" run "${tags[@]}"
done
