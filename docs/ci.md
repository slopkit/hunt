# Hunt in CI

For GitLab, and for [Pile](#hunt-in-pile).

`templates/hunt.yml` is a GitLab CI/CD catalog component. It gives a product four jobs and a command, `hunt select`, that decides which Scenarios a merge request needs. Decisions: [the selection ADR](adr/2026-12-03-agent-selection-fallbacks-adr.md). Check it end to end with `scripts/test-ci.sh`.

| Job | Runs on | Does |
|---|---|---|
| `hunt-mr` | merge request pipelines | `hunt select` from the diff, `hunt run --ci` on the Selection plus `@smoke`, upload, and one merge request note with the Run Overview |
| `hunt-main` | default-branch pipelines | the full suite, then upload: the Baseline-bearing run that feeds the Experience Map |
| `hunt-nightly` | schedules with `HUNT_SCHEDULE` unset or `full` | the full suite, uploaded. It backstops the Selection |
| `hunt-mapping` | schedules with `HUNT_SCHEDULE=mapping` (`enable_mapping: true`) | `hunt run --map` (a Mapping Run), then upload, so the index the merge requests read is fresh |

## Copy-paste

```yaml
# .gitlab-ci.yml
stages: [test]

include:
  - component: $CI_SERVER_FQDN/slopkit/hunt/hunt@0.1.0
    inputs:
      hunt_version: "0.1.0"
      environment_url: "https://staging.example.com"   # the Reference Environment
      environment_name: staging
      server_url: "https://hunt.example.com"            # or [server] in hunt.toml
      server_project: shop
      setup_command: "npm ci && npx agent-browser install"   # and ffmpeg, for Scenario Videos
      workers: 4
      runner_tags: ["docker"]
```

The Step files import `@slopkit/hunt`, published with each release to the slopkit/hunt npm registry on this GitLab. Point the `@slopkit` scope at it in the product's `.npmrc`, then `npm install @slopkit/hunt@0.1.0`:

```ini
@slopkit:registry=https://gitlab.techtailors.net/api/v4/projects/slopkit%2Fhunt/packages/npm/
```

In CI, `npm ci` reaches it with the job token when the product's project is allowed in slopkit/hunt's job token allowlist (or the packages are public).

Then, in the product's project settings:

1. **CI/CD variables** (masked): `HUNT_TOKEN`, the Hosted Service project token; `HUNT_GITLAB_TOKEN`, a project access token with the `api` scope and Developer role, which lets the job post the merge request note (without it the job still uploads and prints the link). Name them differently with the `token_var` and `gitlab_token_var` inputs.
2. **Schedules**: one nightly with no variables (full run). With Mapping Runs, another with `HUNT_SCHEDULE=mapping` and `enable_mapping: true`.
3. Make sure runners can reach `environment_url` and the Hosted Service.

## Inputs

| Input | Default | |
|---|---|---|
| `hunt_version` | none | Hunt release. Required for `download` and `cargo`. Pin it |
| `install_method` | `download` | `download` fetches `download_url` (`{version}` replaced; default the project's generic package registry, `hunt-linux-amd64`, a cram self-extracting binary that needs no Nix), `cargo` installs the tag `<hunt_version>` from the repository, `none` when `hunt` is already in the image |
| `image` | `node:26-bookworm` | needs git, curl, sed and the runtime of your Step Host. Add `jq` to update the merge request note in place instead of posting a new one |
| `setup_command` | none | shell run in `project_dir` after the install: dependencies, the browser |
| `project_dir` | `.` | where `hunt.toml` is |
| `workers` | `4` | Step Hosts; `@controlled` Scenarios still run alone |
| `smoke_tags` | `@smoke` | the tag expression that always runs in merge requests |
| `unmapped_threshold`, `shared_ratio`, `select_args` | `0`, `0.5`, none | the fallback rules below; extra `hunt select` flags |
| `run_args` | none | extra `hunt run` flags for every job (for example `-t 'not @prod-only'`) |
| `server_url`, `server_project` | none | written as `[server]` when `hunt.toml` has none |
| `token_var`, `gitlab_token_var` | `HUNT_TOKEN`, `HUNT_GITLAB_TOKEN` | names of the masked variables |
| `environment_url`, `environment_name` | none | `HUNT_ENVIRONMENT_URL` is exported for Steps to read; the name is recorded with uploads |
| `reference_environment` | `true` | only then do main, nightly and mapping runs upload. Set `false` when `environment_url` is not the Reference Environment |
| `job_prefix`, `stage_mr`, `stage_main`, `stage_nightly` | `hunt`, `test` | job and stage names |
| `runner_tags`, `resource_group` | `[]`, `hunt-environment` | runner tags; one job at a time per Environment |
| `enable_mr`, `enable_main`, `enable_nightly`, `enable_mapping` | `true`, `true`, `true`, `false` | switch jobs on and off |
| `mapping_args`, `artifact_expire_in` | none, `14 days` | |

Artifacts: `.hunt/ci/` (the selection, its reasoning as JSON, the Cucumber Messages file and the upload receipt) and `.hunt/runs/` (screenshots, Screens). Hunt has no JUnit output; the Cucumber Messages file is the machine-readable result, and GitLab's job log and the Run Overview are the human ones.

The merge request job needs the base commit: the component sets `GIT_DEPTH: 0`, and fetches `CI_MERGE_REQUEST_DIFF_BASE_SHA` when it is still missing.

## `hunt select`

```console
$ hunt select --diff "$CI_MERGE_REQUEST_DIFF_BASE_SHA...$CI_COMMIT_SHA" --out .hunt/ci/selection.txt
hunt select: index from hosted run 456c7372c6c595aa (3 Scenarios)
hunt select: selected: 2 of 3 Scenarios: 1 always, 1 from 1 changed file(s), 0 not in the index
$ hunt run --ci --scenarios-from .hunt/ci/selection.txt
```

`--out` holds Scenario ids (`<feature path>:<line>`), one per line, from the checkout being tested; `hunt run --scenarios-from FILE` runs exactly those (and combines with `-t`). `--json` prints the whole decision on stdout.

Changes come from `--diff BASE...HEAD` (`git diff -U0`, so line ranges are known) or `--changed-files FILE` (one path per line; the whole file counts as changed). Paths are relative to the git top level (`--repo-root` to override).

### The index

The index says which files and functions each Scenario touched. Sources, first found wins:

1. `--index FILE`;
2. `.hunt/index.json` in the project directory (the Mapping Run job writes it as an artifact, and the merge request job downloads the default branch's copy through the jobs API, with `CI_JOB_TOKEN`);
3. the Hosted Service: the newest run on `--index-branch` (default `main`, in Pile the default branch) whose `map.json` can be read as an index.

Two formats are read. A Mapping Run's `map.json` is used as it is: one entry per Scenario, folding its Steps' coverage, with the function line ranges. Or a hand-made `index.json`:

```json
{ "version": 1, "commit": "abc123",
  "scenarios": [
    { "feature": "features/signup.feature", "name": "Signing up",
      "files": ["src/signup.ts"],
      "functions": [{ "file": "src/auth.ts", "name": "createUser", "start_line": 10, "end_line": 40 }] } ] }
```

Scenarios are matched by feature file and Scenario name (every Examples row of an Outline shares the name), not by line, so edits to a `.feature` file do not break the index. A feature path matches when one is the other's path suffix, so an index recorded under `/builds/x/features/a.feature` still matches `features/a.feature`. Coverage paths must be relative to the repository root; for a service rooted elsewhere use `--service-prefix api=services/api/`. Line numbers are those of the indexed commit (the old side of the diff). A function without lines counts as its whole file.

### Rules

1. `@smoke` Scenarios (`--always`) always run.
2. A changed file that matches `--ignore` (default `**/*.md`, `docs/**`, `LICENSE`, `.gitignore`, `.gitlab/**`) is skipped.
3. A changed `.feature` file selects its Scenarios.
4. A changed file that is a Step definition (`steps` globs of `hunt.toml`), `hunt.toml` itself, or matches `--full-on` runs **everything**: the index does not say which Scenarios use which Step file.
5. Any other changed file is looked up in the index. Scenarios that list it are selected; when the index has function lines, only those whose functions overlap a changed range.
6. **Fallback to the full suite** when: the diff has code files and there is no index; more than `--unmapped-threshold` changed files (default 0) are not in the index (new files included); a file is used by more than `--shared-ratio` (default 0.5) of the Scenarios in an index of at least four (shared middleware, config).
7. Scenarios the index has never seen (new or renamed) run.
8. An empty selection (no `@smoke`, nothing mapped) runs nothing and the job succeeds.

The nightly job is the backstop for everything the index cannot see: configuration, infrastructure, database changes, dependencies.

### The agent hook

The default is deterministic. To let an LLM or any other program adjust the result, give `--agent-cmd` (through the `select_args` input):

```console
$ hunt select --diff ... --agent-cmd './ci/pick-scenarios'
```

The command runs through `sh -c` with this JSON on stdin and prints `{"add": [ids], "remove": [ids]}` on stdout:

```json
{ "mode": "selected", "reason": "...", "selected": ["features/a.feature:3"], "always": ["features/a.feature:3"],
  "unmapped": [], "changes": [{ "path": "src/a.ts", "ranges": [[10, 12]] }],
  "scenarios": [{ "id": "features/a.feature:3", "feature": "features/a.feature", "name": "...", "tags": ["smoke"], "files": ["src/a.ts"] }] }
```

Unknown ids are ignored, `always` Scenarios cannot be removed, and a failing command or bad output keeps the deterministic selection. A full-suite decision is final: the hook is not consulted for it to shrink.

## Hunt in Pile

`.pile/shared/hunt.toml` is the same for a repository in Pile, as two Checks. `scripts/test-pile.sh` runs their script against a local Hosted Service.

| Check | Runs | Does |
|---|---|---|
| `hunt/thread` | in every Thread | `hunt select` from what the Thread changed, `hunt run --ci` on the Selection plus `@smoke`, upload when there is a Hosted Service |
| `hunt/main` | on the default branch and on schedules | the full suite, then upload |

```toml
# .pile/checks.toml
[use.hunt]
from = "hunt"                 # this repository in your Organisation
version = "X.Y.Z"             # a release of Hunt
file = "hunt"

[use.hunt.with]
setup = "npm ci"
environment_url = "https://staging.example.com"
environment_name = "staging"
server_url = "https://hunt.example.com"    # or [server] in hunt.toml
server_project = "shop"
secrets = ["HUNT_TOKEN"]                   # in secretspec.toml too
```

To test each Thread on its own preview, make one first and name it: `after = "push/preview"`, `thread_url = "$PILE_OUTPUT_PUSH_PREVIEW_URL"` with the shared Check of Push.

**What the Thread shows.** Each run leaves a [Run Page](../CONTEXT.md) as an Artifact, also when it fails: `hunt-12-passed.html`, or `hunt-1-of-12-failed.html` with the Steps, the error and the Screens of every failed Scenario, and the last Screen of each as a picture beside it (10 at most). The page links to the run at the Hosted Service, which has the videos; they are kept [nowhere else](adr/2026-12-22-scenario-videos-server-only-adr.md). `hunt page` writes the same page from any run. A `mask` hides in it what it hides in the screenshots.

**What changed.** Both Checks also say to Pile which Scenarios and Screens there are ([`templates/changes.mjs`](../templates/changes.mjs)), every 5 seconds while the suite runs. Pile compares that with the default branch and shows in the Thread what fails now, what is new and which Screens look different. A Scenario that the Selection left out keeps the result of the version it last ran for. It needs `node` in `packages`, and a Pile that knows `changes` in a Check (its docs/checks.md). A Scenario or a Screen is known by its name: with another name it is a new one.

**What to know**

- The inputs and their defaults are at the top of [the file](../.pile/shared/hunt.toml).
- The binary is the file package `hunt` of your Organisation, `hunt-linux-amd64`, at the version in `[use]` or `hunt_version`. Or put a `hunt` from Nix into `packages`.
- `packages` gives Node.js, Chromium, agent-browser, ffmpeg and a font. A container has no fonts of its own, and Chromium stops at the first text it cannot draw. Add fonts for other scripts, such as `noto-fonts-cjk-sans`, or their text is missing on the screenshots.
- Screenshots depend on the fonts, so write the Baseline with the fonts that the Checks have.
- Every Thread can read a secret that it uses. Give `HUNT_TOKEN` rights for this one project only.
- Runs wait for each other, as `one_at_a_time` says, because they share an Environment.
- There is no Check for a Mapping Run yet. An index that a run on the default branch uploaded is used.

## Not covered

- A Mapping Run needs Stalker Sensors and rat in the Environment ([mapping.md](mapping.md)); `hunt-mapping` is off by default and not exercised by `scripts/test-ci.sh`.
- `download_url` assumes a `hunt` binary is published to the project's generic package registry; until a release does that, use `install_method: none` with your own image, or `cargo`.
- The component is not published to the catalog yet (no release tag); until then include it with `project:`/`ref:`/`file: templates/hunt.yml` and the same `inputs`.
