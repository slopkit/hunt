# Mapping Runs

A Mapping Run records which code each Step touched. It is `hunt run --map`: an ordinary run (same Scenarios, Snapshots and output) plus a `map.json` in the run's artifacts directory.

```console
$ hunt run --map -t "@mapping"
...
Map: 5 Screens, 5 transitions, 14 Steps
  api: 31 functions in 6 files
  browser: 112 functions in 9 files
  .hunt/runs/3f9c.../map.json
```

## The browser

Hunt records what the pages run by itself; the product needs nothing. It asks Chromium which functions of each script and which rules of each stylesheet were used, and which pictures, fonts and other files were loaded. In the map this is the service `browser`. Hunt reads a page before it is left, so what a click does right before the next page opens counts too.

A script or stylesheet is found in the repository by its source map, or by its exact text, or else by its address. So:

- **Serve source maps** in the build that the Mapping Run plays, for everything that is bundled, minified or compiled. Without them a bundle has no lines, and a change in any of its sources is a change of the whole file.
- A file that is served as it is in the repository needs no source map, also when its name gets a hash.
- Scripts that are not from the repository (libraries from a CDN, the browser's own pages) are left out. The run says how many it could not place.

Only the `agent-browser` Adapter on Chromium records this.

## Servers

- Stalker Sensors in the Environment that file Function Coverage: the Node/Bun preload (`STALKER_COVERAGE=1`) and, for a Rust service, `stalker-rust` in a coverage build (see Stalker's `docs/rust.md`).
- Every Sensor keyed by `STALKER_COVERAGE_KEYS=hunt.run,hunt.scenario,hunt.step`. Hunt sends all three as `baggage` on every Step request. A Rust service measures in windows that are slow to close, so key it by `hunt.scenario` alone and set the same `keys` below.
- A place to send to. **Hunt listens itself** when no rat is named: the Step Hosts find the address in `STALKER_ENDPOINT`, so a server that the Steps start sends there. `stalker run -- hunt run --map` also puts the Sensor into every Node and Bun process that the Steps start. For a server that runs already, set `listen` to a fixed address and give it to the server.
- Or rat, reachable from Hunt (plain `http://`), when `rat_url` or `STALKER_ENDPOINT` names one. Hunt then asks it for exactly the Request Key of each Step, so earlier runs are never mixed in.

`[mapping]` in `hunt.toml`:

```toml
[mapping]
# listen = "127.0.0.1:0"                 # where Hunt takes what the Sensors send; port 0 is a free one
# workers = 1                            # more only when every Scenario has processes of its own
# rat_url = "http://127.0.0.1:7410"      # a rat instead. Default: $STALKER_ENDPOINT
# write_key_env = "RAT_WRITE_KEY"        # name of the variable holding rat's write key (Basic auth), if rat has keys
# keys = ["hunt.run", "hunt.scenario", "hunt.step"]   # must equal the Sensors' STALKER_COVERAGE_KEYS
# settle_ms = 1500                       # how long nothing may come before the run counts as complete
```

Without `hunt.run` in `keys`, Hunt filters by Scenario and Step only and rat sums every run's data for them. Without `hunt.step`, what a server ran belongs to the whole Scenario.

What a server did before the first Scenario, such as opening its database, is kept apart as `startup`: a change there concerns every Scenario.

## One Worker

`--map` runs one Worker (`--workers` conflicts with it). A Sensor measures the whole process, so Function Coverage per request is exact only when measured requests do not overlap. When every Scenario starts a server of its own, or no server has a Sensor, `[mapping] workers` runs several. The browser's code is always told apart, because each Scenario has its own browser. See [the ADR](adr/2026-12-03-mapping-runs-one-worker-adr.md).

## `map.json`

```json
{
  "version": 1, "run": "3f9c...", "commit": "abc123...", "workers": 1,
  "scenarios": [{ "id": "features/upgrade.feature:12", "name": "...", "feature": "...", "status": "passed",
    "steps": [{ "index": 2, "text": "When I upgrade", "status": "passed", "screens": ["Account · pro"],
      "services": { "api": { "files": 2, "functions": 7 } },
      "coverage": { "api": { "src/app.rs": { "granularity": "function",
        "functions": [{ "name": "hunt_demo_api::app::upgrade", "line": 210, "column": 1, "endLine": 260, "endColumn": 2, "count": 1 }] } } } }] }],
  "nodes": [{ "id": "Account · pro", "screen": "Account", "state": "pro", "reachedBy": ["features/upgrade.feature:12:3"], "services": { "api": { "files": 2, "functions": 7 } } }],
  "edges": [{ "from": "Pricing", "to": "Account · pro", "traversals": [{ "scenario": "...", "steps": [2, 3] }], "services": {} }],
  "startup": { "api": { "src/db.rs": { "granularity": "function", "functions": [] } } },
  "outline": { "browser": { "web/cart.ts": [[3, 18], [20, 41]] } },
  "totals": { "api": { "files": 6, "functions": 31 } }
}
```

- **Nodes** are the Screens and Screen States Steps declared with `ctx.screen`, named `Screen` or `Screen · State`.
- **Edges** are the Steps between two Screens of a Scenario (`from` is `null` for its first Screen). `steps` lists the Steps since the previous Screen, the last one reaching `to`. `services` of a node or an edge says how much those Steps covered together; the functions are in the file once, at the Steps.
- **Coverage** is `service → file → functions`. A file a Sensor can only report whole (on Bun: a file that a `preload` in `bunfig.toml` loads before Stalker) has `"granularity": "script"` and no functions.
- **`steps`** is a service too: the Step definitions that each Step ran.
- **`outline`** has the first and last line of every function that is known, whether it ran or not. So `hunt select` can tell a function that nobody runs from a line outside functions.
- **`commit`** is the one whose lines these are. A Scenario with **`incomplete`** says why not everything it used is here, and every change plays it.
- Steps that were skipped are not asked about. Steps with no product request, or a product without a Sensor, have empty coverage; the summary line warns when nothing at all was found.
