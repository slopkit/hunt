#!/usr/bin/env bash
# Read-only Data Source against a throwaway MySQL or MariaDB: each of the
# three layers alone, types, limits and TLS. Uses the server on PATH, or
# HUNT_MYSQL_BIN; run it once per server.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
bin="${HUNT_MYSQL_BIN:-}"
if [ -z "$bin" ]; then
  found="$(command -v mariadbd || command -v mysqld || true)"
  [ -n "$found" ] && bin="$(dirname "$found")"
fi
if [ -z "$bin" ]; then
  echo "skip: no MySQL or MariaDB (mysqld not on PATH, set HUNT_MYSQL_BIN)"
  exit 0
fi
state="$(mktemp -d)"
port=$((20000 + RANDOM % 20000))
pid=""
cleanup() { [ -n "$pid" ] && kill "$pid" 2>/dev/null && wait "$pid" 2>/dev/null; rm -rf "$state"; }
trap cleanup EXIT

openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Hunt test CA" -keyout "$state/ca.key" -out "$state/ca.crt" >/dev/null 2>&1
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout "$state/server.key" -out "$state/server.csr" >/dev/null 2>&1
printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n" >"$state/server.ext"
openssl x509 -req -in "$state/server.csr" -CA "$state/ca.crt" -CAkey "$state/ca.key" -CAcreateserial -days 2 \
  -extfile "$state/server.ext" -out "$state/server.crt" >/dev/null 2>&1

args=(--no-defaults --datadir="$state/data" --socket="$state/sock" --bind-address=127.0.0.1 --port="$port"
  --ssl-ca="$state/ca.crt" --ssl-cert="$state/server.crt" --ssl-key="$state/server.key" --log-bin-trust-function-creators=1)
if [ -x "$bin/mariadbd" ]; then
  export HUNT_TEST_MARIADB=1
  "$bin/mariadb-install-db" --no-defaults --datadir="$state/data" --auth-root-authentication-method=normal >"$state/init.log" 2>&1 || { cat "$state/init.log"; exit 1; }
  server="$bin/mariadbd" client="$bin/mariadb"
else
  "$bin/mysqld" --no-defaults --initialize-insecure --datadir="$state/data" >"$state/init.log" 2>&1 || { cat "$state/init.log"; exit 1; }
  server="$bin/mysqld" client="$bin/mysql"
  args+=(--mysqlx=OFF)
fi
"$server" "${args[@]}" >"$state/server.log" 2>&1 &
pid=$!
sql() { "$client" --no-defaults --socket="$state/sock" --user=root --default-character-set=utf8mb4 "$@"; }
for _ in $(seq 100); do sql -e "select 1" >/dev/null 2>&1 && break; sleep 0.2; done
# MariaDB's anonymous local accounts would shadow the test's.
sql -e "drop user if exists ''@localhost, ''@'$(hostname)'"
sql <examples/datasource/setup-mysql.sql || { tail "$state/server.log"; exit 1; }

# The two spell this differently.
if [ -n "${HUNT_TEST_MARIADB:-}" ]; then
  sql -e "set default role reader for hunt_reader"
else
  sql -e "set default role reader to hunt_reader"
fi

echo "== each layer alone, against $(sql -Ne 'select version()')"
HUNT_TEST_MYSQL="127.0.0.1:$port/hunt_test" HUNT_TEST_MYSQL_CA="$state/ca.crt" \
  cargo test --locked -q --test datasource_mysql -- --ignored --test-threads=1

cargo build -q
mkdir "$state/project"
printf '[data_sources.app]\nurl_env = "HUNT_EXAMPLE_DB"\n' >"$state/project/hunt.toml"
HUNT_EXAMPLE_DB="mysql://hunt_ro:pw@127.0.0.1:$port/hunt_test?sslmode=disable" target/debug/hunt -C "$state/project" db
if out=$(HUNT_EXAMPLE_DB="mysql://hunt_rw:pw@127.0.0.1:$port/hunt_test?sslmode=disable" target/debug/hunt -C "$state/project" db 2>&1); then
  echo "FAIL: a writing account was not refused: $out"
  exit 1
fi
grep -q "refusing to use role" <<<"$out"
echo "ok: hunt db accepts the reading account and refuses the writing one"
