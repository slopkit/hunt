#!/usr/bin/env bash
# End to end for the GitLab CI component (templates/hunt.yml): render the jobs'
# scripts exactly as GitLab would (inputs substituted), then run them against
# a throwaway product repo (examples/hosted) with a local `hunt serve` and a
# mock GitLab notes API. Needs yq (mikefarah), jq, python3, git.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for t in yq jq python3 git curl; do command -v "$t" >/dev/null || { echo "skip: $t not found"; exit 0; }; done
(cd packages/hunt && npm install --no-audit --no-fund >/dev/null 2>&1 && npm run build --silent)
(cd examples/hosted && npm install --no-audit --no-fund >/dev/null 2>&1)
cargo build -q
scripts/bundle-assets.sh
hunt="$root/target/debug/hunt"
work="$(mktemp -d)"
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$work"; }
trap cleanup EXIT
fail() { echo "FAIL: $*"; exit 1; }
ok() { echo "ok: $*"; }

# ---- render the component: render <job> [input=value ...] -> a shell script on stdout
render() {
  local job=$1; shift
  python3 -I - "$root/templates/hunt.yml" "$job" "$@" <<'PY'
import json, re, subprocess, sys, tempfile, os
path, job, *overrides = sys.argv[1:]
text = open(path).read()
spec, body = text.split("\n---\n", 1)
open_spec = subprocess.run(["yq", "-o=json", "select(document_index==0) | .spec.inputs", path], capture_output=True, text=True, check=True).stdout
inputs = {k: v.get("default", "") for k, v in json.loads(open_spec).items()}
for o in overrides:
    k, v = o.split("=", 1); inputs[k] = v
def val(v):
    if v is True: return "true"
    if v is False: return "false"
    if isinstance(v, (list, dict)): return json.dumps(v)
    return str(v)
body = re.sub(r"\$\[\[ inputs\.(\w+) \]\]", lambda m: val(inputs[m.group(1)]), body)
with tempfile.NamedTemporaryFile("w", suffix=".yml", delete=False) as f:
    f.write(body); p = f.name
def q(expr):
    return subprocess.run(["yq", "-r", expr, p], capture_output=True, text=True, check=True).stdout
pre = q(".\".hunt-prepare\".script[0]"); up = q(".\".hunt-upload\".script[0]")
n = int(q(f'.\"{job}\".script | length').strip())
last = q(f'.\"{job}\".script[{n-1}]')
sys.stdout.write(pre + "\n" + up + "\n" + last)
os.unlink(p)
PY
}

# ---- mock GitLab notes API: POST creates, PUT updates, GET lists
cat > "$work/mockgl.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs
notes = []
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, code, obj):
        b = json.dumps(obj).encode(); self.send_response(code)
        self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def _body(self):
        n = int(self.headers.get("content-length", 0)); return parse_qs(self.rfile.read(n).decode()).get("body", [""])[0]
    def _auth(self):
        if self.headers.get("PRIVATE-TOKEN") != "gl-secret": self._send(401, {}); return False
        return True
    def do_GET(self):
        if self.path == "/state": return self._send(200, notes)
        if self._auth(): self._send(200, list(reversed(notes)))
    def do_POST(self):
        if self._auth():
            notes.append({"id": len(notes) + 1, "body": self._body()}); self._send(201, notes[-1])
    def do_PUT(self):
        if self._auth():
            i = int(self.path.split("?")[0].rsplit("/", 1)[1]); notes[i - 1]["body"] = self._body(); self._send(200, notes[i - 1])
s = HTTPServer(("127.0.0.1", 0), H); print(s.server_port, flush=True); s.serve_forever()
PY
python3 -I "$work/mockgl.py" > "$work/gl.port" &
pids+=($!)
for _ in $(seq 50); do [ -s "$work/gl.port" ] && break; sleep 0.1; done
gl="http://127.0.0.1:$(cat "$work/gl.port")"

# ---- the Hosted Service
token="s3cret-token-for-shop"
"$hunt" serve --listen 127.0.0.1:0 --data "$work/data" --project "shop=$token" >"$work/server.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do grep -q listening "$work/server.log" && break; sleep 0.1; done
url="$(sed -n 's/.*listening on \(http[^ ]*\).*/\1/p' "$work/server.log")"
[ -n "$url" ] || { cat "$work/server.log"; fail "the server did not start"; }

# ---- the product repo: examples/hosted plus a third Scenario, @smoke on the first
repo="$work/product"
mkdir -p "$repo/src" && cd "$repo"
git init -q -b main . && git config user.email t@t && git config user.name t
cp -r "$root/examples/hosted/features" "$root/examples/hosted/steps" "$root/examples/hosted/package.json" "$root/examples/hosted/hunt.toml" .
ln -s "$root/examples/hosted/node_modules" node_modules
printf 'node_modules\n.hunt\n' > .gitignore
sed -i 's/^  Scenario: Signing up/  @smoke\n  Scenario: Signing up/' features/signup.feature
cat >> features/signup.feature <<'F'

  Scenario: The pricing page again
    Given the app is open at "/pricing"
    Then they see the "pricing" Screen
F
for f in signup pricing other shared; do echo "export const $f = 1;" > "src/$f.ts"; done
echo "# product" > README.md
export HUNT_TOKEN="$token"
cp hunt.toml "$work/hunt.toml.orig"
printf '\n[server]\nurl = "%s"\nproject = "shop"\n' "$url" >> hunt.toml
PATH="$root/target/debug:$PATH" hunt run >/dev/null            # writes the Baseline and sends its images
cp "$work/hunt.toml.orig" hunt.toml                             # the repo's hunt.toml has no [server]
git add -A && git commit -qm "main"
base="$(git rev-parse HEAD)"
ls features/__snapshots__ >/dev/null || fail "no snapshots committed"

# ---- the index, as a Mapping Run's map.json would carry it, uploaded from main
cat > "$work/index.json" <<'J'
{"version":1,"scenarios":[
 {"feature":"features/signup.feature","name":"Signing up lands on the welcome Screen","files":["src/signup.ts"]},
 {"feature":"features/signup.feature","name":"The pricing page","files":["src/pricing.ts"]},
 {"feature":"features/signup.feature","name":"The pricing page again","files":["src/other.ts"]}]}
J

# ---- run a job's script like the runner would: `sh -e`, env as GitLab sets it
job() { # job <name> <env...> -- <input=value...>
  local name=$1; shift
  local envs=(); while [ "$1" != "--" ]; do envs+=("$1"); shift; done; shift
  render "$name" install_method=none server_url="$url" server_project=shop environment_name=staging "$@" > "$work/job.sh"
  set +e
  out="$(cd "$repo" && env "${envs[@]}" PATH="$root/target/debug:$PATH" CI_API_V4_URL="$gl/api/v4" CI_PROJECT_ID=1 \
    CI_COMMIT_SHORT_SHA=abc1234 CI_JOB_TOKEN=x CI_DEFAULT_BRANCH=main HUNT_GITLAB_TOKEN=gl-secret sh -e "$work/job.sh" 2>&1)"
  code=$?
  set -e
  git -C "$repo" checkout -q -- hunt.toml   # a CI job starts from a fresh checkout
}
expect() { # expect <code> <pattern> <description>
  [ "$code" = "$1" ] || { echo "$out"; fail "$3: exit $code, want $1"; }
  grep -q -- "$2" <<<"$out" || { echo "$out"; fail "$3: no /$2/"; }
  ok "$3"
}
main_env=(CI_PIPELINE_SOURCE=push CI_COMMIT_BRANCH=main CI_COMMIT_REF_NAME=main "CI_COMMIT_SHA=$base")

job hunt-main "${main_env[@]}" -- workers=2
expect 0 "Uploaded run\|Run Overview:" "main job: full run, uploaded to the Hosted Service"
grep -q "3 passed" <<<"$out" || { echo "$out"; fail "main runs all 3 Scenarios"; }
printf '\n[server]\nurl = "%s"\nproject = "shop"\n' "$url" >> "$repo/hunt.toml"
(cd "$repo" && PATH="$root/target/debug:$PATH" hunt upload --map "$work/index.json" --branch main --commit "$base" >/dev/null)
git -C "$repo" checkout -q -- hunt.toml
ok "index uploaded as a main-branch run's map.json"

# ---- merge request: change src/pricing.ts only
mr() { # mr <iid>: env for an MR pipeline at the repo's HEAD
  echo "CI_PIPELINE_SOURCE=merge_request_event" "CI_MERGE_REQUEST_IID=$1" "CI_MERGE_REQUEST_DIFF_BASE_SHA=$base" "CI_COMMIT_SHA=$(git -C "$repo" rev-parse HEAD)" CI_COMMIT_REF_NAME=feature
}
git -C "$repo" checkout -q -b feature
echo "export const pricing = 2;" > "$repo/src/pricing.ts"
git -C "$repo" commit -qam "change pricing"
job hunt-mr $(mr 7) -- workers=2
expect 0 "index from hosted run" "MR job: the index came from the Hosted Service"
grep -q "selected: 2 of 3 Scenarios" <<<"$out" || { echo "$out"; fail "MR selects the signup smoke and the pricing Scenario, not the third"; }
[ "$(wc -l < "$repo/.hunt/ci/selection.txt")" = 2 ] || fail "selection.txt has 2 ids"
grep -q "2 passed" <<<"$out" || { echo "$out"; fail "MR ran 2 Scenarios"; }
ok "MR job: 2 of 3 Scenarios (@smoke + the one mapped to src/pricing.ts)"
[ "$(curl -s "$gl/state" | jq length)" = 1 ] || fail "one MR note"
note="$(curl -s "$gl/state" | jq -r '.[0].body')"
grep -q "overview.svg" <<<"$note" && grep -q "hunt-run-overview" <<<"$note" || { echo "$note"; fail "note has the Run Overview"; }
svg_url="$(sed -n 's/^!\[Run Overview\](\(.*\))$/\1/p' <<<"$note")"
curl -sSf "$svg_url" | grep -q "<svg" || fail "the Run Overview URL in the note serves an SVG"
ok "MR note posted with a working Run Overview link"
[ -s "$repo/.hunt/ci/messages.ndjson" ] || fail "Cucumber Messages artifact"
ok "Cucumber Messages artifact written"

echo "export const pricing = 3;" > "$repo/src/pricing.ts"; git -C "$repo" commit -qam "again"
job hunt-mr $(mr 7) -- workers=2
expect 0 "selected: 2 of 3" "MR job again"
[ "$(curl -s "$gl/state" | jq length)" = 1 ] || fail "second run updates the note, not a second note"
ok "second MR run updated the same note"

# unmapped file: full run
echo "export const n = 1;" > "$repo/src/new.ts"; git -C "$repo" add -A; git -C "$repo" commit -qm "new file"
job hunt-mr $(mr 7) -- workers=2 
expect 0 "full: 1 changed file(s) not in the index" "MR job: unmapped file falls back to the full suite"
grep -q "3 passed" <<<"$out" || fail "full run ran 3"
# ... unless the threshold tolerates it
job hunt-mr $(mr 7) -- workers=2 unmapped_threshold=1
expect 0 "selected: 2 of 3" "MR job: unmapped_threshold=1 tolerates it"

# docs only: smoke only
git -C "$repo" checkout -q -b docs "$base"
echo "more" >> "$repo/README.md"; git -C "$repo" commit -qam docs
job hunt-mr $(mr 8) -- workers=1
expect 0 "selected: 1 of 3" "MR job: a README change runs @smoke only"

# an agent command adds a Scenario
job hunt-mr $(mr 8) -- workers=1 "select_args=--agent-cmd 'jq -c \"{add: [.scenarios[] | select(.name==\\\"The pricing page again\\\") | .id]}\"'"
expect 0 "agent added 1" "MR job: --agent-cmd adds a Scenario"
grep -q "2 passed" <<<"$out" || { echo "$out"; fail "agent's Scenario ran"; }

# nightly: full run, uploaded
job hunt-nightly CI_PIPELINE_SOURCE=schedule CI_COMMIT_BRANCH=main CI_COMMIT_REF_NAME=main "CI_COMMIT_SHA=$base" -- workers=2
expect 0 "Run Overview:" "nightly job: full run, uploaded"
grep -q "3 passed" <<<"$out" || fail "nightly ran 3"

# a failing run keeps its exit code but still uploads and notes
git -C "$repo" checkout -q feature
sed -i 's/<h1>Pricing<\/h1>/<h1>Pricing!<\/h1>/' "$repo/steps/app.ts"; git -C "$repo" commit -qam "break pricing"
job hunt-mr $(mr 9) -- workers=2
[ "$code" = 1 ] || { echo "$out"; fail "a changed Snapshot fails the MR job"; }
grep -q "full: steps/.*changed" <<<"$out" || { echo "$out"; fail "a Step definition change runs the full suite"; }
note="$(curl -s "$gl/state" | jq -r '.[0].body')"
curl -sSf "$(sed -n 's/^!\[Run Overview\](\(.*\))$/\1/p' <<<"$note")" | grep -q ">Failed<" || fail "the note's Run Overview says Failed"
ok "a failing run fails the job but still uploads and posts a failed Run Overview (Step definition change: full suite)"
echo "ci: all checks passed"
