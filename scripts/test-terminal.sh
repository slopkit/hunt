#!/usr/bin/env bash
# Tapes: VHS drives examples/terminal's mycli in a shell asciinema records;
# expectations pass and fail; two recordings are compared side by side; a
# Step plays the Tape. Needs vhs, asciinema, agg and ffmpeg (the dev shell).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for tool in vhs asciinema agg ffmpeg; do
  command -v "$tool" >/dev/null || { echo "skip: $tool not on PATH"; exit 0; }
done
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/terminal && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
hunt="$root/target/debug/hunt"
ex=examples/terminal
rm -rf "$ex/.hunt"

# expect <exit code> <grep pattern> <command...>
expect() {
  local want=$1 pattern=$2; shift 2
  set +e; out=$("$@" 2>&1); code=$?; set -e
  if [ "$code" != "$want" ] || ! grep -q -- "$pattern" <<<"$out"; then
    echo "FAIL: $* exited $code, want $want and /$pattern/"; echo "$out"; exit 1
  fi
  echo "ok: $pattern"
}
newest() { ls -td "$ex"/.hunt/runs/*/ | grep -v compare | head -1 | xargs basename; }

expect 0 'ExpectExit 2' "$hunt" -C $ex tape list
expect 0 '1 passed, 0 failed' env MYCLI_DELAY=0.6 "$hunt" -C $ex tape run
slow=$(newest)
dir=$ex/.hunt/runs/$slow/tapes/download
test -s "$dir/download.cast" && test -s "$dir/download.mp4" && test -s "$dir/index.html"
grep -q '"m","$ rm out.txt"' "$dir/download.cast"        # commands are markers
grep -q '133;D;2' "$dir/download.cast"                   # exit statuses are in the stream
! grep -q 'mktemp' <(grep '"m"' "$dir/download.cast")    # the hidden setup has no marker
! grep -q '"command"' <(head -1 "$dir/download.cast")    # the session command (PATH) is not kept

# A changed greeting fails one expectation and points into the recording.
expect 1 'jump: .*index.html#t=' env MYCLI_DELAY=0.1 MYCLI_GREETING="hi from mycli 2" "$hunt" -C $ex tape run
grep -q 'output was:' <<<"$out"
fast=$(newest)

# Side by side: the slow download and the fast one line up, so `rm out.txt`
# starts at the same moment in both aligned recordings.
expect 1 '2 difference(s)' "$hunt" -C $ex tape compare "$slow/download" "$fast/download" --video --check --out "$ex/.hunt/cmp"
grep -q '≠ .* \$ cat out.txt' <<<"$out"
# When `rm out.txt` starts running: its OSC 133 C mark, after its marker.
starts() { tail -n +2 "$1" | jq -rs 'map(select(.[1] != "r")) | (map(.[2] == "$ rm out.txt") | index(true)) as $m | .[$m:] | map(select(.[1] == "o" and (.[2] | contains("\u001b]133;C")))) | .[0][0]'; }
a=$(starts "$ex/.hunt/cmp/before.cast"); b=$(starts "$ex/.hunt/cmp/after.cast")
[ -n "$a" ] && [ "$a" = "$b" ] || { echo "FAIL: rm out.txt starts at $a and $b"; exit 1; }
echo "ok: rm out.txt starts at $a s on both sides"
test -s "$ex/.hunt/cmp/side-by-side.mp4" && test -s "$ex/.hunt/cmp/index.html"
expect 0 '0 difference(s)' "$hunt" tape compare "$ex/.hunt/runs/$slow/tapes/download" "$ex/.hunt/runs/$slow/tapes/download/download.cast" --out "$ex/.hunt/same"

# The other shells Hunt marks commands in: same checks, their own syntax.
shells=$(mktemp -d)
trap 'rm -rf "$shells"' EXIT
mkdir "$shells/tapes"
printf '[terminal]\ntapes = "tapes"\noutputs = ["gif"]\n' >"$shells/hunt.toml"
for shell in zsh fish nu; do
  command -v "$shell" >/dev/null || { echo "skip: $shell not on PATH"; continue; }
  cat >"$shells/tapes/$shell.tape" <<TAPE
Set Shell $shell
Hide
Type "cd /"
Enter
Show
Type "echo 'hello from $shell'"
Enter
ExpectExit 0
Expect /^hello from $shell$/
Type "sh -c 'echo oops; exit 3'"
Enter
ExpectExit 3
Expect "oops"
ExpectNot "hello"
Enter
Type "no-such-command-here"
Enter
ExpectExit $([ "$shell" = nu ] && echo 1 || echo 127)
Type "pwd"
Enter
ExpectExit 0
Expect /^\/$/
TAPE
  expect 0 '1 passed, 0 failed' "$hunt" -C "$shells" tape run "$shells/tapes/$shell.tape"
  echo "ok: expectations in $shell"
done
printf 'Set Shell osh\nType "true"\nEnter\nExpectExit 0\n' >"$shells/osh.tape"
expect 2 'use `Set Shell` with one of: bash, zsh, fish, nu' "$hunt" -C "$shells" tape run "$shells/osh.tape"

# From a Step.
expect 0 '1 passed' "$hunt" -C $ex run
expect 1 'Expect "hello from mycli"' env MYCLI_GREETING=x "$hunt" -C $ex run
echo "terminal: all ok"
