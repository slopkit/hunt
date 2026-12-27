#!/usr/bin/env bash
# Runs examples/stubs against a real Decoy on every available runtime.
# DECOY_BIN defaults to the decoy worktree next to this repo in the pot stack.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
decoy_bin="${DECOY_BIN:-$root/../decoy/target/release/decoy}"
if [ ! -x "$decoy_bin" ]; then
  echo "skip: no Decoy binary at $decoy_bin (set DECOY_BIN)"
  exit 0
fi
(cd packages/hunt && npm run build --silent)
(cd examples/stubs && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q

state="$(mktemp -d)"
"$decoy_bin" serve --state-dir "$state" --control-listen 127.0.0.1:17411 \
  --proxy-listen 127.0.0.1:17412 --no-dns --no-tls >"$state/decoy.log" 2>&1 &
decoy_pid=$!
trap 'kill $decoy_pid 2>/dev/null; rm -rf "$state"' EXIT
for _ in $(seq 50); do curl -sf http://127.0.0.1:17411/health >/dev/null && break; sleep 0.1; done
curl -sf http://127.0.0.1:17411/ca.pem >"$state/ca.pem"

export DECOY_URL=http://127.0.0.1:17411
export HTTPS_PROXY=http://127.0.0.1:17412 HTTP_PROXY=http://127.0.0.1:17412
export NO_PROXY=127.0.0.1,localhost
export NODE_USE_ENV_PROXY=1 NODE_EXTRA_CA_CERTS="$state/ca.pem" DENO_CERT="$state/ca.pem"

for runtime in node bun "deno run -A"; do
  command -v "${runtime%% *}" >/dev/null || { echo "skip: ${runtime%% *}"; continue; }
  echo "== $runtime"
  ./target/debug/hunt -C examples/stubs --runtime "$runtime" run
done
left=$(curl -s http://127.0.0.1:17411/rules | grep -o '"id"' | wc -l || true)
echo "Decoy Rules left after the run: $left"
[ "$left" = 0 ]
