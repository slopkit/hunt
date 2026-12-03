# ADR: Mapping Runs use one Worker and key Function Coverage by run, Scenario and Step

**Status:** Accepted  
**Date:** 2026-12-03  
**Deciders:** SlopKit maintainers  

## Context

The [Mapping Runs ADR](./2026-12-01-mapping-runs-from-stalker-adr.md) says a Mapping Run is parallel on Controlled Environments, with each Worker routed to its own isolated product process. Hunt has no router to isolated processes yet: the stack runs one api and one web. Stalker's Sensors count functions per process, not per request (V8 precise coverage deltas, LLVM counters that cannot be read per task), so two measured requests that overlap would mix their functions. The Rust Sensor queues measured requests, which keeps Function Coverage exact but serializes the product. Node's Sensor reports `exact=false` when keys overlap.

rat adds up every delta that matches a filter, so querying by Scenario and Step alone also returns what earlier Mapping Runs recorded for the same Step.

## Decision

- `hunt run --map` runs with **one Worker**, whatever `--workers` or `hunt.toml` say (`--map` conflicts with `--workers`). Steps in a Scenario already run one after another, so measured requests never overlap, and `@controlled` Scenarios need no special case. Parallel Mapping Runs against isolated processes stay the goal; the Worker count is the only thing that changes when that router exists.
- Sensors file Function Coverage under the Request Key `hunt.run,hunt.scenario,hunt.step` (`STALKER_COVERAGE_KEYS`), and Hunt asks rat for that exact `request_key` per Step. Data from earlier runs is never mixed in. `[mapping] keys` in `hunt.toml` names the key; without `hunt.run` Hunt falls back to Scenario and Step filters and says so in the docs.
- After the run Hunt asks rat once per executed Step, asks again after `settle_ms` for the Steps that came back empty (Sensors may still be delivering), and writes `<artifacts>/<run>/map.json`: Screens and Screen States as nodes, the Steps between two Screens as edges, and every Step, node and edge annotated with the functions, files and services covered. The Experience Map (H12) reads this file.
- The coverage of a node or edge is the merged coverage of the Steps since the previous Screen of the Scenario (up to and including the Step that reached it): the `Then` that shows a Screen usually covers little, the `When` before it covers the handler.

## Consequences

- A Mapping Run is as slow as a serial run, and the Rust api is slower while instrumented.
- A Step with no product request, or a product without a Sensor, has an empty coverage; the summary says so.
- Hunt reads rat over plain HTTP only, with an optional write key from an environment variable.
- The Sensors in the Environment must use the same `STALKER_COVERAGE_KEYS` as Hunt's `[mapping] keys`.
