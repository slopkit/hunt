#!/usr/bin/env bash
# Entrypoint of the Checks in .pile/shared/hunt.toml, `pile.sh thread` or
# `pile.sh main`. See "Hunt in Pile" in docs/ci.md.
#
# It leaves what the Thread shows in hunt-page/. The Check attaches that by
# itself, also when it fails, so nothing here talks to Pile but for the binary.
# What templates/changes.mjs reads for "What changed" is in .hunt/ci/.
set -euo pipefail
what="${1:-}"
case "$what" in thread | main) ;; *) echo "Usage: pile.sh thread|main" >&2; exit 2 ;; esac
: "${PILE_URL:?runs in a Pile Check}" "${PILE_ORG:?}" "${PILE_COMMIT:?}"
page="$PWD/hunt-page"

if ! command -v hunt >/dev/null; then
  version="${HUNT_CI_VERSION:-${HUNT_CI_USED:?}}"
  bin="$(mktemp -d)"
  # The header comes from stdin: arguments show in `ps`.
  printf 'Authorization: Bearer %s\n' "$PILE_TOKEN" |
    curl --fail --silent --show-error --location --header @- -o "$bin/hunt" \
      "$PILE_URL/pkg/$PILE_ORG/files/hunt/$version/hunt-linux-amd64" ||
    { echo "there is no Hunt release $version in $PILE_ORG: set the input hunt_version, or put hunt into packages" >&2; exit 1; }
  chmod +x "$bin/hunt"
  export PATH="$bin:$PATH"
fi
hunt --version
[ -n "${HUNT_ENVIRONMENT_URL:-}" ] || unset HUNT_ENVIRONMENT_URL
# A Check's container gives the browser no way to make its own sandbox.
export AGENT_BROWSER_ARGS="${AGENT_BROWSER_ARGS:---no-sandbox}"
if [ -z "${AGENT_BROWSER_EXECUTABLE_PATH:-}" ] && browser="$(command -v chromium)"; then
  export AGENT_BROWSER_EXECUTABLE_PATH="$browser"
fi

# Nor does it have fonts, and Chromium dies on a page whose text it cannot draw.
# Those of the packages are in the store, but nothing says where.
if [ -z "${FONTCONFIG_FILE:-}" ] && [ ! -e /etc/fonts/fonts.conf ]; then
  FONTCONFIG_FILE="$(mktemp -d)/fonts.conf"
  {
    printf '<?xml version="1.0"?>\n<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">\n<fontconfig>\n'
    for fonts in /nix/store/*/share/fonts; do
      [ ! -d "$fonts" ] || printf '  <dir>%s</dir>\n' "$fonts"
    done
    printf '  <cachedir prefix="xdg">fontconfig</cachedir>\n</fontconfig>\n'
  } >"$FONTCONFIG_FILE"
  export FONTCONFIG_FILE
fi

cd "${HUNT_CI_PROJECT_DIR:-.}"
if [ -n "${HUNT_CI_SERVER_URL:-}" ] && ! grep -q '^\[server\]' hunt.toml; then
  printf '\n[server]\nurl = "%s"\nproject = "%s"\n' "$HUNT_CI_SERVER_URL" "${HUNT_CI_SERVER_PROJECT:-}" >>hunt.toml
fi
[ -z "${HUNT_CI_SETUP:-}" ] || bash -euo pipefail -c "$HUNT_CI_SETUP"
mkdir -p .hunt/ci
rm -f .hunt/ci/{list.json,selection.txt,messages.ndjson,ended}
trap 'touch .hunt/ci/ended' EXIT
# All Scenarios, also those that a Thread does not run. The suite says itself what is wrong with it.
hunt list --json >.hunt/ci/list.new && mv .hunt/ci/list.new .hunt/ci/list.json || true
messages=.hunt/ci/messages.ndjson
run=(--ci --workers "${HUNT_CI_WORKERS:-4}" --messages "$messages")
note=""

# These two are lists of arguments as somebody types them, quotes included.
select_args=() run_args=()
eval "select_args=(${HUNT_CI_SELECT_ARGS:-})"
eval "run_args=(${HUNT_CI_RUN_ARGS:-})"

if [ "$what" = thread ]; then
  # Without a commit to compare with, everything can be affected.
  changes=(--full)
  [ -z "${PILE_BASE:-}" ] || changes=(--diff "$PILE_BASE...$PILE_COMMIT")
  hunt select "${changes[@]}" --always "${HUNT_CI_SMOKE_TAGS:-@smoke}" \
    --out .hunt/ci/selection.txt --json "${select_args[@]}" >.hunt/ci/selection.json
  if [ ! -s .hunt/ci/selection.txt ]; then
    echo "nothing selected, nothing to run"
    exit 0
  fi
  note="$(sed -n 's/^ *"reason": "\(.*\)",$/\1/p' .hunt/ci/selection.json | head -n 1)"
  run+=(--scenarios-from .hunt/ci/selection.txt)
fi

status=0
hunt run "${run[@]}" "${run_args[@]}" || status=$?

environment=()
[ -z "${HUNT_CI_ENVIRONMENT:-}" ] || environment=(--environment "$HUNT_CI_ENVIRONMENT")
run_url=""
if grep -q '^\[server\]' hunt.toml && [ -n "${HUNT_TOKEN:-}" ]; then
  if hunt upload --json --messages "$messages" "${environment[@]}" >.hunt/ci/upload.json; then
    run_url="$(sed -n 's/.*"runUrl":"\([^"]*\)".*/\1/p' .hunt/ci/upload.json)"
    echo "Run: $run_url"
  else
    echo "the run could not be uploaded to the Hosted Service" >&2
  fi
fi
# The result is the suite's, whatever becomes of the page.
hunt page --out "$page" --messages "$messages" --run-url "$run_url" --note "$note" "${environment[@]}" ||
  echo "the page for the Thread could not be written" >&2
exit "$status"
