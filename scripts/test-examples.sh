#!/usr/bin/env bash
# Runs the example suite under every available JavaScript runtime.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/basic && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
for runtime in node bun "deno run -A"; do
  if ! command -v "${runtime%% *}" >/dev/null; then
    echo "skip: ${runtime%% *} not on PATH"
    continue
  fi
  echo "== $runtime"
  ./target/debug/hunt -C examples/basic --runtime "$runtime" run
done

if command -v agent-browser >/dev/null; then
  (cd examples/browser && npm install --no-audit --no-fund >/dev/null 2>&1)
  for runtime in node bun; do
    command -v "$runtime" >/dev/null || continue
    echo "== browser on $runtime"
    rm -rf examples/browser/features/__snapshots__
    ./target/debug/hunt -C examples/browser --runtime "$runtime" run
  done
else
  echo "skip: agent-browser not on PATH"
fi
