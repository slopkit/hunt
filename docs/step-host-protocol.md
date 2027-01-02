# Step Host protocol (v0.1)

`hunt run` starts a **Step Host** in the runtime set in `hunt.toml` (`node`, `bun`, `deno run -A`, ...). The host loads the product's Step definitions and runs Steps when the core asks it to. See the [ADR](adr/2026-12-01-gherkin-rust-core-ts-step-host-adr.md).

## Transport

JSON-RPC 2.0. Each message is one JSON object on one line: the core writes to the host's stdin and reads from its stdout. The host's stderr is passed through to the user. The host must keep stdout for the protocol; the TypeScript host sends `console.log` to stderr.

Both sides send requests. The core does not wait for one exchange to finish before handling requests from the host, so a Step can call core services while its `step.run` is pending.

## Core → host

| Method | Params | Result |
|---|---|---|
| `initialize` | `{ protocolVersion, stepFiles: string[] }` | `{ protocolVersion, runtime, definitions: [{ keyword, pattern, location, lines }] }` |
| `scenario.start` | `{ id, feature, name, tags, runId, traceId, trace }` | `null`. Runs `Before` hooks. |
| `step.run` | `{ scenarioId, index, keyword, type, text, docString?, table?, trace, captureValue? }` | `{ status, durationMs, error?: { message, stack }, candidates?, definition?, arguments?, value? }` |
| `scenario.end` | `{ id }` | `null`. Runs `After` hooks. An error fails the Scenario. |
| `shutdown` | `null` | `null`, then the host exits. |

`status` is one of `passed`, `failed`, `undefined` (no definition matches), or `ambiguous` (more than one matches; `candidates` lists them). The core marks the Steps after a non-passing Step as `skipped` without sending them.

Steps are matched in the host, using Cucumber Expressions or regular expressions. A doc string and then a data table are appended to the Step function's arguments.

## Trace context

The core gives every Scenario run one W3C trace id and every Step a new span id. `step.run.trace` is `{ traceId, spanId, traceparent, baggage }`, and `baggage` is `hunt.run=<run>,hunt.trace=<trace id>,hunt.scenario=<scenario id>,hunt.step=<index>`. `scenario.start.trace` is the same without `hunt.step`, for `Before` hooks. `hunt.trace` has a fixed length, so it is the entry to match on with a substring test: `hunt.scenario=x.feature:1` is a prefix of `x.feature:12`. In the SDK, `ctx.trace` and `ctx.traceHeaders()` expose it, and `ctx.fetch` adds it to requests, merging with any `baggage` the Step sets. Decoy Rules for Stubs match on `hunt.trace`, and Stalker files Function Coverage under the same entries.

## Host → core

| Method | Kind | Params |
|---|---|---|
| `log` | notification | `{ scenarioId, message }` |

Browser, Snapshot, Stub and Clock Shift services are added here as Hunt grows. Every call from `ctx.call()` carries `scenarioId`. Unknown methods get error `-32601`.

## Versioning

`PROTOCOL_VERSION` is `major.minor`. The core and the host refuse to talk when the major versions differ. Minor versions only add methods or optional fields.

`step.run` also reports which definition matched and what it captured, for Cucumber Messages: `definition` is the index into the `initialize` result's `definitions`, and `arguments` is a list of `{ group: { start, value, children }, parameterTypeName }` (as in Cucumber Messages' `StepMatchArgument`). Each `initialize` definition has `regex: true` when its pattern is a regular expression, and `lines`, how many lines it has from the one in `location`, which a Mapping Run keeps. With `captureValue: true` (Explorations) the Step's return value comes back as `value`, as JSON.
