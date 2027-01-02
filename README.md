# SlopKit Hunt

[![AI:X, written by AI](https://img.shields.io/badge/AI-EXECUTE-grey?style=flat&logoSize=auto&labelColor=13171f)](https://wito.dev/blog/my-ai-philosophy)

End-to-end testing toolkit for deployed products. Runs Gherkin Scenarios and builds an Experience Map for product and design.

Vocabulary: [CONTEXT.md](CONTEXT.md). Decisions: [docs/adr/](docs/adr/). Developed inside the [stack-hunt](https://gitlab.techtailors.net/slopkit/stack-hunt) pot stack.

## Status

Early. Implemented so far (see `PLAN.md` in the stack):

- `hunt init`: asks about the project (Step Host runtime, Features directory, Step glob, optional Hosted Service) and writes a `hunt.toml`; `--yes` takes the defaults.
- `hunt create scenario <name>` / `hunt create step <name>`: writes a new `.feature` file with one Scenario, or a new Step definition file. `<name>` may be a path, so `auth/login` writes `features/auth/login.feature` and `steps/auth/login.ts` using the paths in `hunt.toml`. `--force` overwrites.
- `hunt list [FEATURE...] [--tags EXPR]`: Features, Scenarios (Backgrounds, Rules, Outlines expanded) and Steps from `.feature` files.
- `hunt steps`: the Step definitions a Step Host loads.
- `hunt run [FEATURE[:LINE]...] [--tags EXPR] [--workers N] [--format text|json|message] [--messages FILE]`: runs Scenarios through Step Hosts ([protocol](docs/step-host-protocol.md)). With `--workers N` (or `workers` in `hunt.toml`) N Step Host processes run Scenarios in parallel; Scenarios tagged `@controlled` run alone. Results print as one block per Scenario, in Scenario order. `--format message` / `--messages FILE` write Cucumber Messages ([docs/runner.md](docs/runner.md), `scripts/test-runner.sh`).
- `hunt run --map`: a Mapping Run. It records which functions, style rules and files each Step used in the browser, and in servers with a Stalker Sensor, and writes them to `<artifacts>/<run>/map.json` with the Screens and transitions ([docs/mapping.md](docs/mapping.md), `scripts/test-mapping.sh`).
- `hunt explore [STEP]... [--save FILE]`: an Exploration, inline Steps (arguments or stdin) run once against the same Step definitions, printing each Step's result and return value, recording nothing ([docs/explorations.md](docs/explorations.md), `scripts/test-explore.sh`).
- Data Sources: `ctx.db.query(sql, params)` reads a Postgres configured in `hunt.toml`, read-only three ways (read-only transactions, a role without write privileges, queries only); `hunt db` checks the role ([docs/data-sources.md](docs/data-sources.md), `scripts/test-datasource.sh`).
- Trace context: every Step gets a `traceparent` and `baggage` (`hunt.run`, `hunt.trace`, `hunt.scenario`, `hunt.step`); `ctx.fetch` sends them.
- Browser: `ctx.browser` (open, click, fill, text, waitFor, emulate, screenshot, snapshot, vitals, a11y..., and `playwright()` for the rest) through the agent-browser Browser Adapter, one browser per Scenario run, with the Step's trace headers on every request ([docs/browser.md](docs/browser.md)).
- Scenario Videos: with a hosted service configured, `hunt run` records each Scenario's browser and sends the video to the service, which keeps the only copy for 30 days ([docs/browser.md](docs/browser.md#scenario-videos)).
- Stubs: `ctx.stub(rule)` registers a Decoy Rule scoped to the Scenario run (a fixed `respond`, or a `handler` module that Decoy runs, see `examples/stubs`), `ctx.stubCalls()` reads Decoy's Call Journal, and the Rules are removed when the Scenario ends (`scripts/test-stubs.sh`).
- Clock Shifts: `ctx.clock.shift("15d")`, `shiftTo`, `advance`, `freeze`, `reset` go to every Clock Driver (Jetlag through `HUNT_JETLAG_URLS`, plus product drivers from `ClockDriver(...)`), and a Scenario that shifted the clock is reset when it ends ([docs/clock.md](docs/clock.md), `scripts/test-clock.sh`).
- Snapshots and Screens: `ctx.expect(value).toMatchSnapshot(name?)` and `.toMatchInlineSnapshot()` with Serializers, `ctx.screen(name, state?, {mask})` with automatic screenshot Snapshots, `hunt run -u` / `--ci`, Jest-format `__snapshots__/*.snap` ([docs/snapshots.md](docs/snapshots.md), `scripts/test-snapshots.sh`).
- Hosted service: `hunt serve` stores runs and screenshot media, builds the Experience Map from the main branch, and draws a Run Overview image per run; `hunt upload` sends a run, `[server]` in `hunt.toml` lets `hunt run` fetch missing Baseline images so other machines verify screenshots ([docs/hosted.md](docs/hosted.md), `scripts/test-hosted.sh`).
- GitLab CI: the catalog component `templates/hunt.yml` runs merge requests on the Scenarios `hunt select` picks from the diff plus `@smoke`, the full suite on main and nightly, and posts the Run Overview to the merge request; `hunt run --scenarios-from FILE` runs a selection ([docs/ci.md](docs/ci.md), `scripts/test-ci.sh`).
- Pile and [Crank](https://code.slopkit.dev/slopkit/crank): the package in [`crank/`](crank/mod.ts) is a step that plays the Scenarios a change can affect, or all of them, and shows each one with its Screens ([docs/ci.md](docs/ci.md#hunt-in-pile), `scripts/test-crank.sh`). `hunt page` writes a page with pictures of what failed from any run.
- Command-line programs: `hunt tape run` plays [VHS](https://github.com/charmbracelet/vhs) Tapes with `Expect`, `ExpectNot` and `ExpectExit` lines in a shell recorded by asciinema, and writes the recording (`.cast`, `asciinema play`), VHS's videos and an embeddable player page. `hunt tape compare` lines two Recordings up command by command and plays them side by side, jumping between differences (`--video` for a side-by-side MP4). Steps play Tapes with `ctx.terminal.tape()` ([docs/terminal.md](docs/terminal.md), `scripts/test-terminal.sh`).
- `@slopkit/hunt` (`packages/hunt`): `Given`/`When`/`Then`/`Step`, `Before`/`After`, Cucumber Expressions. Runs on Node and Bun.

## Install

Each release (tag `X.Y.Z`) publishes:

- `hunt-linux-amd64`, a [cram](https://gitlab.techtailors.net/slopkit/cram) self-extracting binary that runs on any x86-64 Linux without Nix: `https://gitlab.techtailors.net/api/v4/projects/slopkit%2Fhunt/packages/generic/hunt/X.Y.Z/hunt-linux-amd64`. It checks HTTPS certificates (hosted service, Postgres data sources, telemetry) against the system's CA bundle, so the machine needs one (`ca-certificates` on Debian or Alpine, `cacert` in a Nix image; `SSL_CERT_FILE` points elsewhere).
- `hunt-assets-<sha256>.tar.gz` beside it: the stylesheets, scripts and fonts of `hunt serve`'s pages. `hunt serve` fetches this file (0.7 MB) the first time it starts and keeps it ([docs/hosted.md](docs/hosted.md#the-pages-assets)). No other command needs it.
- `@slopkit/hunt` (the Step SDK) to this project's npm registry (see [docs/ci.md](docs/ci.md) for the `.npmrc` line).
- The `hunt` CI/CD component in the catalog: `$CI_SERVER_FQDN/slopkit/hunt/hunt@X.Y.Z`.

## Install with Nix

`flake.nix` builds the CLI and the SDK (`nix/package.nix` is also `callPackage`-able):

```console
$ nix build .#hunt        # result/bin/hunt
$ nix build .#hunt-sdk    # result/lib/node_modules/@slopkit/hunt, with its dependencies
```

`.#hunt` has the assets of `hunt serve`'s pages in `bin/assets` and fetches nothing. `.#hunt-slim` is what a release packs: the same binary without them ([ADR](docs/adr/2027-01-01-assets-on-demand-adr.md)) and with only the shared libraries it loads ([ADR](docs/adr/2026-12-30-release-closure-adr.md)).

A product links the SDK into its `node_modules/@slopkit/hunt` (or installs `@slopkit/hunt` from npm) so the default Step Host path resolves.

[`rig/`](rig/flake.nix) is a [Rig](https://rig.slopkit.dev/) workspace with the layer `hunt` (the CLI, the SDK at `$HUNT_SDK`, node, bun, a browser and the `hunt` skill) and an agent that writes and runs Hunt suites. The layer builds from the revision it is read from. Another workspace takes it as a flake input, with Rig's layers `node`, `agent-browser` and `chromium` beside it:

```nix
inputs.hunt.url = "git+https://gitlab.techtailors.net/slopkit/hunt?ref=main&dir=rig/layers/hunt";
```

## Telemetry

The `hunt` CLI sends anonymous usage telemetry to [SlopKit Analytics](https://analytics.slopkit.dev): one event per command. The first command that records prints a notice to stderr.

- Collected: an anonymous installation ID, the command name (`run`, `create scenario`...), exit code, duration, hunt version, OS and architecture, and whether it ran in CI.
- Never collected: arguments, paths, file contents, environment variables, tokens or secrets, user identity.

Turn it off with any of:

- `hunt analytics off` (writes `enabled = false` to `~/.config/hunt/analytics.toml`; `hunt analytics on` turns it back on, `hunt analytics` prints the setting)
- `DO_NOT_TRACK=1`
- `SLOPKIT_ANALYTICS=off`

The dev shell and CI set `DO_NOT_TRACK=1`, so tests never send telemetry. `hunt serve` and `hunt-server` record nothing while serving; a `hunt serve` records one event when it exits.

## Releasing

A release is one manual pipeline run; nothing is edited by hand.

1. Run a pipeline on `main` with `CRAM_BUMP_PART` set to `patch`, `minor` or `major`: Build → Pipelines → Run pipeline (branch `main`, variable `CRAM_BUMP_PART`), or `glab ci run -b main --variables CRAM_BUMP_PART:minor`.
2. Play the manual `cram:bump` job in that pipeline.

`cram:bump` (from the [`slopkit/cram` release component](https://gitlab.techtailors.net/slopkit/cram)) runs `cram bump hunt <part>`, which rewrites `version` in `cram.toml` and in every `version_files` entry together:

- `Cargo.lock`
- `crates/*/Cargo.toml`
- `packages/hunt/package.json`
- `packages/hunt/package-lock.json`
- `nix/package.nix`

It commits the result as `hunt X.Y.Z`, tags that commit `X.Y.Z` and pushes both to `main` with the `CRAM_PUSH_TOKEN` CI variable (a protected, masked project access token named `cram-bump`, role Maintainer, scope `write_repository`, expires 2027-12-01; create a new one before then). If any listed file does not carry the current version, the bump writes nothing and the job lists the offenders.

The tag pipeline then releases `X.Y.Z`: `assets:publish` uploads the pages' assets and lets the binary fetch them, and then `cram:release` first runs `cram version check hunt --expect "$CI_COMMIT_TAG"` and fails before building if `cram.toml` or a `version_files` entry disagrees with the tag, then builds the `hunt` binary, signs it with the group's `CRAM_RELEASE_KEY` and publishes both, `npm:publish` pushes `@slopkit/hunt` to the npm registry (once `cram:release` has passed its check; it skips a version that is already published) and `catalog:release` creates the GitLab Release that publishes `templates/` to the CI/CD Catalog. `assets:check` lets the published binary fetch them once more. `nix/package.nix` strips the project's own version from `packages/hunt/package-lock.json` before it computes `npmDepsHash`, so a bump never invalidates that hash; update it only when the dependencies change.

To add a file that carries the release version, list it in `version_files` in [`cram.toml`](cram.toml). To check locally: `cram bump hunt patch` then `git diff`, and `cram version check hunt`.

## Try it

```console
$ devenv shell
$ test                      # cargo tests + the example suite on every runtime on PATH
$ cargo run -q --bin hunt -- -C examples/basic run
```

A product's `hunt.toml`:

```toml
features = "features"
steps = ["steps/**/*.ts"]
runtime = ["bun"]   # or ["node"], ["deno", "run", "-A"]
```
