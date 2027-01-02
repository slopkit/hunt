# Architecture Decision Records

Accepted ADRs for SlopKit Hunt. Vocabulary: [`../../CONTEXT.md`](../../CONTEXT.md). Research: [`../research/`](../research/).

| ADR | Title |
|---|---|
| [2026-12-01](./2026-12-01-gherkin-rust-core-ts-step-host-adr.md) | Gherkin Scenarios, Rust core, TypeScript Steps in a Step Host |
| [2026-12-01](./2026-12-01-hunt-browser-api-agent-browser-first-adr.md) | Hunt's own browser API; agent-browser is the only v1 Adapter |
| [2026-12-01](./2026-12-01-sibling-products-adr.md) | Time, interception and observability are sibling products |
| [2026-12-01](./2026-12-01-stubs-are-decoy-rules-adr.md) | Stubs are Decoy rules scoped by baggage |
| [2026-12-01](./2026-12-01-mapping-runs-from-stalker-adr.md) | Step-to-code mapping from Mapping Runs using Stalker data |
| [2026-12-01](./2026-12-01-jest-style-snapshots-adr.md) | Jest-style Snapshots; MR approval accepts changes |
| [2026-12-02](./2026-12-02-workers-and-cucumber-messages-adr.md) | Workers with their own Step Hosts; Controlled Scenarios run alone; Cucumber Messages |
| [2026-12-02](./2026-12-02-data-sources-in-the-core-adr.md) | Data Sources run in the core, read-only three ways |
| [2026-12-03](./2026-12-03-hosted-service-storage-and-auth-adr.md) | Hosted service: file store, per-project content-addressed media, project tokens |
| [2026-12-03](./2026-12-03-mapping-runs-one-worker-adr.md) | Mapping Runs use one Worker and key Function Coverage by run, Scenario and Step |
| [2026-12-03](./2026-12-03-agent-selection-fallbacks-adr.md) | Merge request selection is deterministic, index-based, and falls back to the full suite |
| [2026-12-20](./2026-12-20-tapes-vhs-asciinema-osc133-adr.md) | Tapes are VHS scripts; asciinema records the shell; OSC 133 marks find commands |
| [2026-12-22](./2026-12-22-scenario-videos-server-only-adr.md) | Scenario Videos are kept on the hosted service only, and expire |
| [2026-12-22](./2026-12-22-playwright-adapter-adr.md) | Playwright is the second Browser Adapter, run from the project's own install |
| [2026-12-22](./2026-12-22-browser-clock-adr.md) | Clock Shifts move the browser's pages by replacing `Date` |
| [2026-12-29](./2026-12-29-playwright-attaches-adr.md) | Steps reach the engine through Playwright, attached to agent-browser's Chrome |
| [2026-12-29](./2026-12-29-run-page-in-pile-adr.md) | In Pile a run leaves a Run Page as an Artifact and says nothing in the Thread |
| [2026-12-30](./2026-12-30-release-closure-adr.md) | The release stays a glibc build and ships only the shared libraries it loads |
| [2027-01-01](./2027-01-01-release-profile-adr.md) | The release is optimized as one unit (`lto`, one codegen unit) |
| [2027-01-01](./2027-01-01-assets-on-demand-adr.md) | `hunt serve` fetches the pages' assets on first use |
| [2027-01-02](./2027-01-02-browser-code-adr.md) | Hunt records the browser's code itself, and takes what Sensors send |
| [2027-01-02](./2027-01-02-selection-by-line-and-name-adr.md) | `hunt select` decides by line, by name, and by what earlier runs found |

Sibling products keep their own ADRs: `slopkit-jetlag`, `slopkit-decoy`, `slopkit-stalker`.
