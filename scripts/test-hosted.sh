#!/usr/bin/env bash
# End to end for the hosted service: start `hunt serve` on a random port, run
# examples/hosted on "machine A" (the Reference Environment), upload, read the
# Experience Map and the Run Overview, then show that "machine B", which has
# only the committed .snap files, verifies screenshots through the service
# where a machine without a [server] fails because it cannot compare them.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/hosted && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
scripts/bundle-assets.sh
hunt="$root/target/debug/hunt"
work="$(mktemp -d)"
server_pid=""
cleanup() { [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true; rm -rf "$work"; }
trap cleanup EXIT

fail() { echo "FAIL: $*"; exit 1; }
ok() { echo "ok: $*"; }

# A machine is a directory with the example and (optionally) a [server].
machine() { # machine <dir> <with-server: yes|no>
  mkdir -p "$1"
  cp -r examples/hosted/features examples/hosted/steps examples/hosted/package.json "$1/"
  rm -rf "$1/features/__snapshots__"
  ln -s "$root/examples/hosted/node_modules" "$1/node_modules"
  cp examples/hosted/hunt.toml "$1/hunt.toml"
  if [ "$2" = yes ]; then
    printf '\n[server]\nurl = "%s"\nproject = "shop"\n' "$url" >> "$1/hunt.toml"
  fi
}
run() { # run <dir> [args...]  (sets $out and $code)
  local dir=$1; shift
  set +e; out=$("$hunt" -C "$dir" "$@" 2>&1); code=$?; set -e
}
expect() { # expect <code> <pattern> -- <description>
  [ "$code" = "$1" ] || { echo "$out"; fail "$3: exit $code, want $1"; }
  grep -q -- "$2" <<<"$out" || { echo "$out"; fail "$3: no /$2/"; }
  ok "$3"
}
api() { curl -sS -H "Authorization: Bearer $token" "$@"; }

token="s3cret-token-for-shop"
font="$(fc-match -f '%{file}' sans 2>/dev/null || true)"
font_args=(); [ -n "$font" ] && [ -f "$font" ] && font_args=(--font "$font")
"$hunt" serve --listen 127.0.0.1:0 --data "$work/data" --project "shop=$token" "${font_args[@]}" >"$work/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 50); do grep -q listening "$work/server.log" && break; sleep 0.1; done
url="$(sed -n 's/.*listening on \(http[^ ]*\).*/\1/p' "$work/server.log")"
[ -n "$url" ] || { cat "$work/server.log"; fail "the server did not start"; }
ok "server at $url"
export HUNT_TOKEN="$token"

# Auth.
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/p/shop/map.json")" = 401 ] || fail "no token must be refused"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Authorization: Bearer nope-nope-nope' "$url/p/shop/map.json")" = 401 ] || fail "wrong token must be refused"
[ "$(curl -s -o /dev/null -w '%{http_code}' -X PUT --data x -H "Authorization: Bearer $token" "$url/p/shop/media/$(printf %064d 0)")" = 422 ] || fail "media must hash to its name"
ok "tokens are required; media must hash to its name"

# Machine A: the Reference Environment, on main.
machine "$work/a" yes
run "$work/a" run
expect 0 "Snapshots: 3 written" "A: Baseline written"
grep -q "sent 3 new Baseline image" <<<"$out" || fail "A should push its Baseline images"
run "$work/a" upload --branch main --commit aaaaaaa1111111
expect 0 "Uploaded run" "A: uploaded"
echo "$out" | sed 's/^/    /'
run_a="$(ls "$work/a/.hunt/runs")"

# Scenario Videos live on the service and nowhere else.
if command -v ffmpeg >/dev/null; then
  videos="$work/a/.hunt/runs/$run_a/videos.json"
  [ -f "$videos" ] || fail "the run lists its Scenario Videos"
  hash="$(jq -r '.[0].hash' "$videos")"
  api -o "$work/v.mp4" "$url/p/shop/videos/$hash"
  [ "$(sha256sum "$work/v.mp4" | cut -d' ' -f1)" = "$hash" ] || fail "the service has the video"
  [ "$(ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$work/v.mp4")" = h264 ] || fail "the video is an H.264 video"
  [ "$(curl -s -o /dev/null -w '%{http_code}' "$url/p/shop/videos/$hash")" = 401 ] || fail "videos need a token"
  api "$url/p/shop/runs/$run_a" | grep -q "<video" || fail "the run page plays the video"
  [ -z "$(find "$work/a" "${TMPDIR:-/tmp}/hunt-videos-$run_a" -name '*.mp4' 2>/dev/null)" ] || fail "no video stays on this machine"
  ok "Scenario Videos: $(jq length "$videos") on the service, none on this machine"
else
  echo "skip: no ffmpeg, Scenario Videos not checked"
fi

map="$(api "$url/p/shop/map.json")"
[ "$(jq '.screens | length' <<<"$map")" = 3 ] || { echo "$map"; fail "the map has 3 Screens"; }
jq -e '.screens[] | select(.name=="welcome") | .states[] | select(.state=="signed-in") | .screenshot | length == 64' <<<"$map" >/dev/null || fail "welcome · signed-in has a screenshot"
jq -e '.edges[] | select(.from=="sign-up" and .to=="welcome · signed-in") | .label | test("sign up as")' <<<"$map" >/dev/null || { echo "$map"; fail "an edge sign-up to welcome labelled by the Step"; }
jq -e '[.screens[].states[].status] | all(. == "passed")' <<<"$map" >/dev/null || fail "all passed"
ok "Experience Map: 3 Screens, Screen State, an edge labelled by the Step, all passed"
api "$url/p/shop/map" | grep -q "Experience Map" || fail "HTML map"
api "$url/p/shop/map" | grep -q "signed-in" || fail "HTML map shows the Screen State"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/p/shop/map?token=$token")" = 200 ] || fail "?token= works for pages"
ok "HTML map page"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/")" = 401 ] || fail "the projects page needs a token"
api "$url/" | grep -q "/p/shop/runs/$run_a" || fail "the projects page links shop's latest run"
ok "projects page"

# Machine B: a fresh checkout. It has the committed .snap files, not the images.
machine "$work/b" yes
machine "$work/c" no
for m in b c; do cp -r "$work/a/features/__snapshots__" "$work/$m/features/"; done
[ ! -e "$work/b/.hunt" ] || fail "B must start without media"

# The page changed (HOSTED_ACCENT): C has no server, so it
# fails without a comparison; B compares.
export HOSTED_ACCENT="#cc2222"
run "$work/c" run
expect 1 "Baseline image .* is not in" "C (no server): a changed screenshot without its Baseline image fails"
grep -q "accept this screenshot with hunt run -u" <<<"$out" || fail "C must say how to go on"
[ -z "$(find "$work/c/.hunt" -name videos.json)" ] || fail "without a server nothing is recorded"
cp -r "$work/c" "$work/c2"
run "$work/c2" run -u
expect 0 "3 updated" "C (no server): hunt run -u accepts them"
(unset HOSTED_ACCENT; "$hunt" -C "$work/c" run >/dev/null 2>&1) || fail "C: unchanged screenshots pass without their images"
run "$work/b" run
expect 1 "fetched 3 Baseline image" "B (server): Baseline images fetched"
grep -q "2 failed" <<<"$out" || { echo "$out"; fail "B should verify, and fail, the changed screenshots (a failing Step skips the rest of its Scenario)"; }
grep -q "unverified" <<<"$out" && fail "B must not report unverified"
ok "B (server): screenshots verified against the fetched Baseline, not unverified"
run "$work/b" upload --branch feature/accent --commit bbbbbbb2222222
expect 0 "Uploaded run" "B: uploaded"
run_b="$(ls "$work/b/.hunt/runs")"

# The main map did not change (B is on another branch); the Run Overview shows
# before and after.
[ "$(api "$url/p/shop/map.json" | jq '.runs | length')" = 1 ] || fail "only main runs build the map"
svg="$(curl -sS "$url/p/shop/runs/$run_b/overview.svg")"   # no token: the run id is the capability
grep -q "<svg" <<<"$svg" && grep -q ">Failed<" <<<"$svg" || fail "overview.svg says Failed"
[ "$(grep -o 'data:image/png;base64' <<<"$svg" | wc -l)" = 4 ] || fail "overview has before and after for 2 changes"
grep -q "feature/accent" <<<"$svg" || fail "overview names the branch"
[ "$(curl -s -o /dev/null -w '%{content_type}' "$url/p/shop/runs/$run_b/overview.svg")" = "image/svg+xml" ] || fail "svg content type"
ok "Run Overview SVG: Failed, 2 before-and-after pairs, public by run id"
curl -sS "$url/p/shop/runs/$run_a/overview.svg" | grep -q ">Passed<" || fail "A's overview says Passed"
if [ ${#font_args[@]} -gt 0 ]; then
  curl -sS -o "$work/o.png" "$url/p/shop/runs/$run_b/overview.png"
  [ "$(head -c 4 "$work/o.png" | tail -c 3)" = "PNG" ] || fail "overview.png is a PNG"
  [ -z "${HUNT_TEST_KEEP:-}" ] || cp "$work/o.png" "$HUNT_TEST_KEEP"
  ok "Run Overview PNG ($(stat -c %s "$work/o.png") bytes)"
else
  echo "skip: no font found (fc-match), PNG not checked"
fi

# Accepting the change: -u on B updates the Baseline and pushes its images.
run "$work/b" run -u
expect 0 "3 updated" "B: -u accepts the new screenshots"
grep -q "sent 1 new Baseline image" <<<"$out" || { echo "$out"; fail "-u should push the new Baseline images"; }
ok "-u pushed the one Baseline image the run upload had not sent"
# Machine D: fresh checkout of B's committed .snap files verifies against them.
machine "$work/d" yes
cp -r "$work/b/features/__snapshots__" "$work/d/features/"
run "$work/d" run
expect 0 "fetched 3 Baseline image" "D: fresh machine fetches the accepted Baseline"
grep -q "3 matched" <<<"$out" || fail "D should match"

# Server restart keeps everything.
kill "$server_pid"; wait "$server_pid" 2>/dev/null || true
"$hunt" serve --listen 127.0.0.1:0 --data "$work/data" --project "shop=$token" >"$work/server2.log" 2>&1 &
server_pid=$!
for _ in $(seq 50); do grep -q listening "$work/server2.log" && break; sleep 0.1; done
url="$(sed -n 's/.*listening on \(http[^ ]*\).*/\1/p' "$work/server2.log")"
[ "$(api "$url/p/shop/runs" | jq length)" = 2 ] || fail "runs survive a restart"
ok "runs and media survive a restart"
echo "hosted: all checks passed"
