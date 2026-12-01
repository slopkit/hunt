# ADR: Step-to-code mapping comes from dedicated Mapping Runs using Stalker data

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

A CI agent picks Scenarios from a code diff, so Hunt needs to know which functions each Step touched, without the product team writing instrumentation code. Route-level spans (OpenTelemetry preload, OBI eBPF) work when Steps run in parallel. Function-level data comes from coverage deltas (V8 precise coverage on Node, `-C instrument-coverage` on Rust), and a delta mixes up every request the process served while it was being taken.

## Decision

- Function-level data is collected only during **Mapping Runs**. On Controlled Environments a Mapping Run is parallel, with each worker routed to its own isolated product process. On staging or production it runs Steps one at a time.
- Ordinary CI and MR runs stay parallel and collect only route-level spans.
- Stalker records the data and rat stores it. Hunt queries rat to build the Step → function/file index, and the CI agent uses the latest index. Scenarios tagged `@smoke` always run, and a nightly full run backstops the selection.

## Consequences

- Rust products need a coverage-instrumented build for their Mapping Runs.
- Bun function-level coverage is unproven. A Bun product may need to run under Node for Mapping Runs.
- Shared middleware appears under every Step and needs down-weighting in the index.
