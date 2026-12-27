#!/usr/bin/env bash
# Read-only Data Source against a throwaway Postgres: each of the three
# layers alone (Rust integration tests), then the example Scenarios on every
# runtime. Needs initdb on PATH (devenv has it) or HUNT_POSTGRES_BIN.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
bin="${HUNT_POSTGRES_BIN:-}"
if [ -z "$bin" ]; then
  initdb_path="$(command -v initdb || true)"
  [ -n "$initdb_path" ] && bin="$(dirname "$initdb_path")"
fi
if [ -z "$bin" ] || [ ! -x "$bin/initdb" ]; then
  echo "skip: no Postgres (initdb not on PATH, set HUNT_POSTGRES_BIN)"
  exit 0
fi
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/datasource && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q

state="$(mktemp -d)"
port=$((20000 + RANDOM % 20000))
trap '"$bin/pg_ctl" -D "$state/data" -m immediate stop >/dev/null 2>&1 || true; rm -rf "$state"' EXIT
"$bin/initdb" -D "$state/data" -A trust -U postgres >/dev/null
# TLS with a private CA, when openssl is there.
tls_ca=""
if command -v openssl >/dev/null; then
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Hunt test CA" \
    -keyout "$state/ca.key" -out "$state/ca.crt" >/dev/null 2>&1
  openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout "$state/data/server.key" -out "$state/server.csr" >/dev/null 2>&1
  printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n" >"$state/server.ext"
  openssl x509 -req -in "$state/server.csr" -CA "$state/ca.crt" -CAkey "$state/ca.key" -CAcreateserial -days 2 \
    -extfile "$state/server.ext" -out "$state/data/server.crt" >/dev/null 2>&1
  chmod 600 "$state/data/server.key"
  printf "ssl = on\nssl_cert_file = 'server.crt'\nssl_key_file = 'server.key'\n" >>"$state/data/postgresql.conf"
  tls_ca="$state/ca.crt"
fi
"$bin/pg_ctl" -D "$state/data" -o "-p $port -k $state -c listen_addresses=127.0.0.1" -l "$state/pg.log" -w start >/dev/null
"$bin/createdb" -h 127.0.0.1 -p "$port" -U postgres hunt_test
"$bin/psql" -h 127.0.0.1 -p "$port" -U postgres hunt_test -v ON_ERROR_STOP=1 -q -f examples/datasource/setup.sql

echo "== each layer alone, against Postgres $("$bin/postgres" --version | awk '{print $3}')"
HUNT_TEST_PG="127.0.0.1:$port/hunt_test" HUNT_TEST_PG_CA="$tls_ca" cargo test --locked -q --test datasource_pg -- --ignored --test-threads=1

hunt=$root/target/debug/hunt
ex=examples/datasource
# TLS is verified; this server's certificate comes from a private CA, so plain URLs say sslmode=disable.
export HUNT_EXAMPLE_DB="postgres://hunt_ro@127.0.0.1:$port/hunt_test?sslmode=disable"
for runtime in node bun "deno run -A"; do
  command -v "${runtime%% *}" >/dev/null || { echo "skip: ${runtime%% *}"; continue; }
  echo "== example on $runtime"
  "$hunt" -C $ex --runtime "$runtime" db
  "$hunt" -C $ex --runtime "$runtime" run --ci | tail -3
done

echo "== roles that can write are refused"
for role in hunt_rw hunt_col hunt_trunc hunt_seq hunt_all hunt_create hunt_super; do
  set +e
  out=$(HUNT_EXAMPLE_DB="postgres://$role@127.0.0.1:$port/hunt_test?sslmode=disable" "$hunt" -C $ex db 2>&1)
  code=$?
  set -e
  if [ "$code" != 1 ] || ! grep -q "refusing to use role" <<<"$out"; then
    echo "FAIL: $role was not refused (exit $code): $out"; exit 1
  fi
  echo "ok: $role: $(sed -E 's/.*which can write: ([^;]*).*/\1/' <<<"$out")"
done
set +e
out=$(HUNT_EXAMPLE_DB="postgres://hunt_rw@127.0.0.1:$port/hunt_test?sslmode=disable" "$hunt" -C $ex run --ci 2>&1)
code=$?
set -e
[ "$code" != 0 ] && grep -q "refusing to use role" <<<"$out" || { echo "FAIL: a run with a writing role passed"; exit 1; }
echo "ok: a run with a writing role fails every Scenario that queries"
