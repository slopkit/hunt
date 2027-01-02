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
3. the Hosted Service: the newest run on `--index-branch` (default `main`, in Pile the default branch) that has a `map.json` (`has_map` in the list of runs).

Two formats are read. A Mapping Run's `map.json` is used as it is: one entry per Scenario, folding its Steps' coverage, with the function line ranges, in the browser too. Or a hand-made `index.json`:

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
2. A changed file that matches `--ignore` or `[select] ignore` (and by default `**/*.md`, `docs/**`, `LICENSE`, `.gitignore`, `.gitlab/**`) is skipped. Name what no Scenario can see: unit tests, the deploy, the Dockerfile.
3. In a changed `.feature` file the Scenarios with changed lines run, and all of them when the lines belong to a Background, a Rule or the Feature itself.
4. `hunt.toml` and what matches `--full-on` or `[select] full_on` runs **everything**.
5. A file with Steps is looked up by the definitions that each Scenario ran. What stands outside them may be a hook, so it runs everything, unless it is a helper whose users the next rules find.
6. In any other file each changed line is looked up:
   - a line in a **function** is for the Scenarios that ran the function, and for nobody when none did;
   - a line in a **style rule** is for the Scenarios that ran the rule, or that run the code with its class names and ids;
   - a line **outside functions** (a constant, a type, a table of texts, a column of a query) is for those who run the code with its name. Hunt looks the name up in the repository at the indexed commit, through other constants too. Types, imports and comments are for nobody;
   - a **new function, type, import, style rule or key** with a name that the product does not have yet changes nothing by itself. What calls it is a change too, and is looked up.
7. **Everything runs** when Hunt cannot tell:
   - the diff has code files and there is no index, or its commit is not in the clone;
   - more than `--unmapped-threshold` changed files (default 0) are not in the index. A new file that only other changed files name is not counted;
   - nobody is found for a line, and more than `--shared-ratio` (default 0.5) of the Scenarios have its file;
   - the code runs when the product starts, before the first Scenario.
8. Scenarios the index has never seen (new, renamed, or not passed in the Mapping Run) run.
9. An empty selection (no `@smoke`, nothing mapped) runs nothing and the job succeeds.

The nightly job is the backstop for everything the index cannot see: configuration, infrastructure, dependencies, and names that code puts together while it runs (`texts[kind]`).

```toml
# hunt.toml
[select]
ignore = ["tests/**", "deploy.nix", "Dockerfile"]   # globs from the top of the repository
full_on = ["package-lock.json"]
service_prefix = { api = "services/api/" }
```

### Results that still hold

A Scenario that passed need not play again until something it uses changes. `--earlier FILE` (or `CRANK_EARLIER`, which Crank sets) says what earlier runs found, newest first:

```json
[{ "commit": "abc123", "tests": [{ "name": "Shop › Buying leaves the page", "status": "pass" }] }]
```

Hunt makes the same decision for the change since each of those commits. A Scenario stays out when it passed there and nothing since concerns it. `--json` names those in `still`, and how many the change concerns in `asked`. A Scenario that failed plays again, and so does every one whose commit is not in the clone.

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

[`crank/`](../crank/mod.ts) is the package `@slopkit/hunt`, a step for [Crank](https://code.slopkit.dev/slopkit/crank) Workflows. Pile runs those for each Thread and after each Landing, and `crank run` runs them on your machine. `scripts/test-crank.sh` plays it against a local Hosted Service.

```ts
// .pile/main.ts, after `crank add @slopkit/hunt`
import { cron, nix, on } from "@slopkit/crank";
import { main } from "@slopkit/crank/pile";
import { scenarios } from "@slopkit/hunt";
import { secrets } from "./org.ts";

const suite = { in: nix("nodejs_26", "chromium", "agent-browser", "ffmpeg", "dejavu_fonts"), env: [secrets.HUNT_TOKEN], alone: "staging" } as const;
const place = { setup: "npm ci", version: "stable", url: "https://staging.example.com", environment: "staging" };

export default main({
  before: { hunt: scenarios({ ...place, affected: true }, suite) },
  after: (landed) => landed.step({ hunt: scenarios({ ...place, affected: true }, suite) }),
});

// Everything, and which code each Scenario uses.
export const nightly = on(cron("0 3 * * *"))
  .step({ hunt: scenarios({ ...place, map: true, sensor: "stable" }, { ...suite, timeout: "2h" }) });
```

`crank steps @slopkit/hunt` lists the inputs with their defaults.

- **Only what a change can affect.** With `affected: true` the step asks [`hunt select`](#hunt-select) first, and always plays what `always` names (`@smoke`). In Pile the change is that of the Thread. Elsewhere it is what `HEAD` has and the default branch of `origin` has not. A Scenario that passed on an earlier push plays again only when [something it uses changed](#results-that-still-hold).
- **What people see.** Each Scenario as it ends, how many the suite has, and the Screens. Pile compares both with the default branch: what fails now, what is new and which Screens look different. A Scenario or a Screen is known by its name: with another name it is a new one. When something fails, the [Run Page](../CONTEXT.md) is there too, with the Steps, the error and the Screens. `hunt page` writes the same page from any run.
- **The Hosted Service.** With `[server]` in `hunt.toml` and `HUNT_TOKEN` in `env`, the run is uploaded, and the step links to it. It has the videos; they are kept [nowhere else](adr/2026-12-22-scenario-videos-server-only-adr.md). Every Thread can read a secret that it uses, so give `HUNT_TOKEN` rights for this one project only.
- **A judge can decide.** With `strict: false` a failed Scenario does not fail the step. It returns `{ passed, failed }`, and a judge says what that means: `.judge((r) => r.failed === 0 || no("…"))`.
- **On the preview of a Thread.** Give `url` the address of an earlier step: `line().step({ site: preview({ … }) }).with((before) => ({ hunt: scenarios({ url: before.site.url }) }))`.
- **A server that all Scenarios share.** `serve: "./serve.sh"` names a command that starts the product, runs the command that it gets as arguments (`"$@"`, which is Hunt), and ends the product. It starts only when there is a Scenario to play.
- **Where Hunt comes from.** `version` fetches a release or a channel. Without it the `hunt` on the `PATH` plays, such as one from a Nix shell.
- **Fonts.** A container has none of its own, and Chromium stops at the first text it cannot draw. The step finds those among the Nix packages. Add fonts for other scripts, such as `noto-fonts-cjk-sans`, or their text is missing on the screenshots. Screenshots depend on the fonts, so write the Baseline with those that the step has.
- **A Mapping Run each night.** `affected` needs an index. `map: true` plays all Scenarios and uploads the map, so run that on the default branch every night. `sensor: "stable"` also fetches [Stalker](https://stalker.slopkit.dev) and plays under `stalker run`, which records a Node or Bun server that the Steps start. Without an index everything plays.
- **Each Screen as its Scenario ends.** A run that is stopped halfway keeps what it has shown.

## Not covered

- A Mapping Run knows a server's code only with Stalker Sensors in it ([mapping.md](mapping.md)); `hunt-mapping` is off by default and not exercised by `scripts/test-ci.sh`.
- `download_url` assumes a `hunt` binary is published to the project's generic package registry; until a release does that, use `install_method: none` with your own image, or `cargo`.
- The component is not published to the catalog yet (no release tag); until then include it with `project:`/`ref:`/`file: templates/hunt.yml` and the same `inputs`.
