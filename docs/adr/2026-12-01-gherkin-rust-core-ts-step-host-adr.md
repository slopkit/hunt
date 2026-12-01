# ADR: Gherkin Scenarios, Rust core, TypeScript Steps in a Step Host

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Scenarios are written by agents, run in CI without agents, read by product and design, and reused Step by Step in Explorations. The rest of slopkit (Rig, rat) is Rust. Product teams write TypeScript and choose their own runtime (Node, Bun or Deno). We looked at Gauge (Markdown specs), cucumber-js, cucumber-rs, and the tools in ACCELQ's 2026 BDD roundup. The commercial no-code platforms keep tests outside git, and the rest are dormant or tied to one language.

## Decision

- Scenarios are Gherkin `.feature` files in the product repo (`e2e/`).
- The `hunt` core is Rust. It parses `.feature` files with the `gherkin` crate, schedules runs, and owns the browser API, Snapshots, Screens, the Decoy and Jetlag integrations, and uploads.
- Step definitions are TypeScript written against a Hunt npm package. `hunt run` spawns a **Step Host** in the runtime command the product configures (`node`, `bun`, `deno`...). The two processes talk over stdio JSON-RPC: the core asks the host to run Steps, and Steps call back into the core for browser, Snapshot and Stub operations.
- There is no embedded JS engine and no bundling in Hunt. Steps import npm packages normally.

## Alternatives considered

1. **cucumber-js runtime with plugins.** Snapshots with `-u`, Explorations and Mapping Runs don't fit its hook model. **Rejected.**
2. **All Rust (cucumber-rs).** Every product team and agent would have to write Rust Steps. **Rejected.**
3. **Rust core with TS Steps in an embedded engine (deno_core or QuickJS).** npm packages and Node APIs in Steps would be limited. **Rejected.**
4. **Gauge Markdown specs.** Thinly maintained since 2021, and agents know Gherkin far better. **Rejected.**
5. **TS package as the entry point, with the Rust core as an N-API addon or sidecar.** N-API support and prebuilt binaries differ per runtime and platform. **Rejected.**

## Consequences

- The JSON-RPC protocol between core and Step Host becomes a public contract, so it needs versioning.
- Gherkin `@tags` can't attach to individual Steps, so Screens are declared by an explicit Step or from inside Step code.
- A Step's language and the core's language differ, so stack traces cross the process boundary and need source maps passed through.
