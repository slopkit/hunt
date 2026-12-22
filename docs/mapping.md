# Mapping Runs

A Mapping Run records which code each Step touched. It is `hunt run --map`: an ordinary run (same Scenarios, Snapshots and output) plus a `map.json` in the run's artifacts directory.

```console
$ hunt run --map -t "@mapping"
...
Map: 5 Screens, 5 transitions, 14 Steps
  api: 31 functions in 6 files
  web: 12 functions in 2 files
  .hunt/runs/3f9c.../map.json
```

## What it needs

- Stalker Sensors in the Environment that file Function Coverage with rat: the Node/Bun preload (`STALKER_COVERAGE=1`) and, for a Rust service, `stalker-rust` in a coverage build (see Stalker's `docs/rust.md`).
- Every Sensor keyed by `STALKER_COVERAGE_KEYS=hunt.run,hunt.scenario,hunt.step`. Hunt asks rat for exactly that Request Key per Step, so earlier runs are never mixed in. Hunt sends all three as `baggage` on every Step request.
- rat reachable from Hunt (plain `http://`). `[mapping]` in `hunt.toml`:

```toml
[mapping]
rat_url = "http://127.0.0.1:7410"        # default: $STALKER_ENDPOINT, else this
# write_key_env = "RAT_WRITE_KEY"        # name of the variable holding rat's write key (Basic auth), if rat has keys
# keys = ["hunt.run", "hunt.scenario", "hunt.step"]   # must equal the Sensors' STALKER_COVERAGE_KEYS
# settle_ms = 1500                       # wait before asking again for Steps that came back empty
```

Without `hunt.run` in `keys`, Hunt filters by Scenario and Step only and rat sums every run's data for them.

## One Worker

`--map` always runs one Worker (`--workers` conflicts with it). A Sensor measures the whole process, so Function Coverage per request is exact only when measured requests do not overlap. See [the ADR](adr/2026-12-03-mapping-runs-one-worker-adr.md).

## `map.json`

```json
{
  "version": 1, "run": "3f9c...", "workers": 1,
  "scenarios": [{ "id": "features/upgrade.feature:12", "name": "...", "feature": "...", "status": "passed",
    "steps": [{ "index": 2, "text": "When I upgrade", "status": "passed", "screens": ["Account · pro"],
      "services": { "api": { "files": 2, "functions": 7 } },
      "coverage": { "api": { "src/app.rs": { "granularity": "function",
        "functions": [{ "name": "hunt_demo_api::app::upgrade", "line": 210, "column": 1, "endLine": 260, "endColumn": 2, "count": 1 }] } } } }] }],
  "nodes": [{ "id": "Account · pro", "screen": "Account", "state": "pro", "reachedBy": ["features/upgrade.feature:12:3"], "services": {}, "coverage": {} }],
  "edges": [{ "from": "Pricing", "to": "Account · pro", "traversals": [{ "scenario": "...", "steps": [2, 3] }], "services": {}, "coverage": {} }],
  "totals": { "api": { "files": 6, "functions": 31 } }
}
```

- **Nodes** are the Screens and Screen States Steps declared with `ctx.screen`, named `Screen` or `Screen · State`.
- **Edges** are the Steps between two Screens of a Scenario (`from` is `null` for its first Screen). `steps` lists the Steps since the previous Screen, the last one reaching `to`. An edge's and a node's `coverage` is the merge of those Steps' coverage, with counts summed.
- **Coverage** is `service → file → functions`. A file a Sensor can only report whole (on Bun: a file that a `preload` in `bunfig.toml` loads before Stalker) has `"granularity": "script"` and no functions.
- Steps that were skipped are not asked about. Steps with no product request, or a product without a Sensor, have empty coverage; the summary line warns when nothing at all was found.
