#!/usr/bin/env bash
# Writes the asset bundle of a cargo-built `hunt` next to it, so `hunt serve`
# finds its pages' stylesheets and scripts: bundle-assets.sh [BINARY] [OUT-DIR].
# Defaults: target/debug/hunt and target/debug/assets. Nix packages do this in
# postInstall (nix/package.nix).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
bin="${1:-$root/target/debug/hunt}"
out="${2:-$(dirname "$bin")/assets}"
cargo build -q --release --manifest-path "$root/crates/hunt-assets/Cargo.toml"
"$root/crates/hunt-assets/target/release/hunt-assets" "$bin" "$out" >/dev/null
