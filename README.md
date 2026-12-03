# SlopKit Hunt

End-to-end testing toolkit for deployed products. Runs Gherkin Scenarios and builds an Experience Map for product and design.

Vocabulary: [CONTEXT.md](CONTEXT.md). Decisions: [docs/adr/](docs/adr/). Developed inside the [stack-hunt](https://gitlab.techtailors.net/slopkit/stack-hunt) pot stack.

## Status

Early. Implemented so far (see `PLAN.md` in the stack):

- `hunt list [--tags EXPR]`: Features, Scenarios (Backgrounds, Rules, Outlines expanded) and Steps from `.feature` files.
- `hunt steps`: the Step definitions a Step Host loads.
- `hunt run [--tags EXPR] [--workers N] [--format text|json|message] [--messages FILE]`: runs Scenarios through Step Hosts ([protocol](docs/step-host-protocol.md)). With `--workers N` (or `workers` in `hunt.toml`) N Step Host processes run Scenarios in parallel; Scenarios tagged `@controlled` run alone. Results print as one block per Scenario, in Scenario order. `--format message` / `--messages FILE` write Cucumber Messages ([docs/runner.md](docs/runner.md), `scripts/test-runner.sh`).
- `hunt run --map`: a Mapping Run. One Worker, then each Step's Function Coverage is read from rat and written to `<artifacts>/<run>/map.json` as Screens, transitions and the functions, files and services they covered ([docs/mapping.md](docs/mapping.md)).
- `hunt explore [STEP]... [--save FILE]`: an Exploration, inline Steps (arguments or stdin) run once against the same Step definitions, printing each Step's result and return value, recording nothing ([docs/explorations.md](docs/explorations.md), `scripts/test-explore.sh`).
- Data Sources: `ctx.db.query(sql, params)` reads a Postgres configured in `hunt.toml`, read-only three ways (read-only transactions, a role without write privileges, queries only); `hunt db` checks the role ([docs/data-sources.md](docs/data-sources.md), `scripts/test-datasource.sh`).
- Trace context: every Step gets a `traceparent` and `baggage` (`hunt.run`, `hunt.trace`, `hunt.scenario`, `hunt.step`); `ctx.fetch` sends them.
- Browser: `ctx.browser` (open, click, fill, text, waitFor, screenshot, snapshot, vitals, a11y...) through the agent-browser Browser Adapter, one browser per Scenario run, with the Step's trace headers on every request ([docs/browser.md](docs/browser.md)).
- Stubs: `ctx.stub(rule)` registers a Decoy Rule scoped to the Scenario run (a fixed `respond`, or a `handler` module that Decoy runs, see `examples/stubs`), `ctx.stubCalls()` reads Decoy's Call Journal, and the Rules are removed when the Scenario ends (`scripts/test-stubs.sh`).
- Clock Shifts: `ctx.clock.shift("15d")`, `shiftTo`, `advance`, `freeze`, `reset` go to every Clock Driver (Jetlag through `HUNT_JETLAG_URLS`, plus product drivers from `ClockDriver(...)`), and a Scenario that shifted the clock is reset when it ends ([docs/clock.md](docs/clock.md), `scripts/test-clock.sh`).
- Snapshots and Screens: `ctx.expect(value).toMatchSnapshot(name?)` and `.toMatchInlineSnapshot()` with Serializers, `ctx.screen(name, state?, {mask})` with automatic screenshot Snapshots, `hunt run -u` / `--ci`, Jest-format `__snapshots__/*.snap` ([docs/snapshots.md](docs/snapshots.md), `scripts/test-snapshots.sh`).
- Hosted service: `hunt serve` stores runs and screenshot media, builds the Experience Map from the main branch, and draws a Run Overview image per run; `hunt upload` sends a run, `[server]` in `hunt.toml` lets `hunt run` fetch missing Baseline images so other machines verify screenshots ([docs/hosted.md](docs/hosted.md), `scripts/test-hosted.sh`).
- GitLab CI: the catalog component `templates/hunt.yml` runs merge requests on the Scenarios `hunt select` picks from the diff plus `@smoke`, the full suite on main and nightly, and posts the Run Overview to the merge request; `hunt run --scenarios-from FILE` runs a selection ([docs/ci.md](docs/ci.md), `scripts/test-ci.sh`).
- `@slopkit/hunt` (`packages/hunt`): `Given`/`When`/`Then`/`Step`, `Before`/`After`, Cucumber Expressions. Runs on Node and Bun.

## Install

Each release (tag `X.Y.Z`) publishes:

- `hunt-linux-amd64`, a [cram](https://gitlab.techtailors.net/slopkit/cram) self-extracting binary that runs on any x86-64 Linux without Nix: `https://gitlab.techtailors.net/api/v4/projects/slopkit%2Fhunt/packages/generic/hunt/X.Y.Z/hunt-linux-amd64`.
- `@slopkit/hunt` (the Step SDK) to this project's npm registry (see [docs/ci.md](docs/ci.md) for the `.npmrc` line).
- The `hunt` CI/CD component in the catalog: `$CI_SERVER_FQDN/slopkit/hunt/hunt@X.Y.Z`.

## Install with Nix

`flake.nix` builds the CLI and the SDK (`nix/package.nix` is also `callPackage`-able, which the Rig `hunt` layer uses):

```console
$ nix build .#hunt        # result/bin/hunt
$ nix build .#hunt-sdk    # result/lib/node_modules/@slopkit/hunt, with its dependencies
```

A product links the SDK into its `node_modules/@slopkit/hunt` (or installs `@slopkit/hunt` from npm) so the default Step Host path resolves.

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
