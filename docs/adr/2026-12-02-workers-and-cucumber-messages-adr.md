# ADR: Workers with their own Step Hosts, Controlled Scenarios run alone, Cucumber Messages in Scenario order

**Status:** Accepted  
**Date:** 2026-12-02  
**Deciders:** SlopKit maintainers  

## Context

Runs get long, so Hunt must run Scenarios in parallel. Some Scenarios hold the whole Environment (a Clock Shift moves every process at once), and Cucumber's tooling (HTML reports, query libraries) reads Cucumber Messages.

## Decision

- `hunt run --workers N` (or `workers` in `hunt.toml`) starts N Step Host processes, one per Worker. Step files, `ctx.state` and module state are per Worker. Browser sessions, Snapshots and Stubs are shared services keyed by Scenario run, and were already safe for that.
- Scenarios start in order from one queue. A Scenario tagged `@controlled` (directly or through its Feature, Rule or Examples) takes the whole Environment: it waits for running Scenarios, and nothing starts until it is done. A reader-writer gate does this, taken together with the queue, so order is kept.
- Results print as one block per Scenario, in Scenario order, whichever Worker finishes first. `ctx.log` lines are kept with the Scenario and printed under their Step. The summary and the Cucumber Messages stream are therefore the same for any worker count.
- `hunt run --format message` writes Cucumber Messages (NDJSON) to stdout, and `--messages FILE` to a file. Hunt builds the `gherkinDocument` and `pickle` messages itself from the same parse it runs, and the Step Host reports which definition matched and what it captured, so `testCase` carries `stepDefinitionIds` and match arguments. The output is checked against the official schema and the reference Gherkin implementation.

## Alternatives considered

- **One Step Host with concurrent Scenarios.** Step files keep module state, and a crashed Scenario could take the others with it. **Rejected.**
- **Running `@controlled` Scenarios in a separate phase after the parallel ones.** It changes the order for no gain over a gate. **Rejected.**
- **Streaming each Scenario's messages as soon as it finishes.** Valid, but the stream differs from run to run, and diffs and tests get harder. **Rejected** for now.

## Consequences

- A Step that keeps state outside Hunt (a shared database row, a fixed port) must be made parallel-safe by the product, or its Scenario tagged `@controlled`.
- A slow Scenario holds back the printing of later Scenarios until it finishes.
