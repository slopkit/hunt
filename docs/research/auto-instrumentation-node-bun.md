# Zero-code step-to-code mapping: Node.js and Bun

Researched 2026-12-01. [U] = unverified. Rust/eBPF is in `auto-instrumentation-rust-ebpf.md`.

## 1. OpenTelemetry Node zero-code
- `@opentelemetry/auto-instrumentations-node`, Apache-2.0, actively maintained in opentelemetry-js-contrib. <https://github.com/open-telemetry/opentelemetry-js-contrib/tree/main/packages/auto-instrumentations-node>
- CJS: `NODE_OPTIONS="--require @opentelemetry/auto-instrumentations-node/register"`.
- ESM: `--experimental-loader=@opentelemetry/instrumentation/hook.mjs --import @opentelemetry/auto-instrumentations-node/register`. The hook still relies on import-in-the-middle. A move to `module.register` is planned (issue #4933). <https://github.com/open-telemetry/opentelemetry-js/blob/main/doc/esm-support.md>
- Config is by env: `OTEL_SERVICE_NAME`, `OTEL_EXPORTER_OTLP_*`, `OTEL_TRACES_EXPORTER`, `OTEL_NODE_ENABLED_INSTRUMENTATIONS`, `OTEL_NODE_DISABLED_INSTRUMENTATIONS`, `OTEL_PROPAGATORS`.
- It covers about 39 libraries: http, undici, express, koa, hapi, nestjs, pg, mysql, mongodb, redis, kafka, grpc, graphql, aws-sdk and others. `fs` is off by default.
- Spans are library-level only (route, db call). They never give function-level data.
- Baggage: the spec default propagators are `tracecontext,baggage`. The http instrumentation extracts the incoming context and injects it on outgoing calls, so baggage should be forwarded. Third-party blogs only. Set `OTEL_PROPAGATORS=tracecontext,baggage` explicitly. Baggage is not copied to span attributes by default. Reading it takes code, either a SpanProcessor or a toolkit-owned preload [U].

## 2. Bun
- Bun has no `--require`. Use `bun --preload ./otel.ts` or `preload` in bunfig.toml. oven-sh/bun#3775 shows `--preload` working. <https://github.com/oven-sh/bun/issues/3775>
- Bun supports AsyncLocalStorage and `node:diagnostics_channel`, including `bindStore`. <https://bun.sh/reference/node/diagnostics_channel>
- `Bun.serve` and native `fetch` emit no diagnostics_channel events, so nothing auto-instruments them. SigNoz and OneUptime guides call for a manual span per request. <https://signoz.io/docs/instrumentation/opentelemetry-bun/>
- Node-style packages (`node:http`, `express`) can work through the compat layer. Datadog advises disabling `fs`. <https://docs.datadoghq.com/opentelemetry/guide/instrument_unsupported_runtimes/>
- Third-party reports say the OTel SDK may not pick up AsyncLocalStorage as its context manager in Bun [U]. Sentry has a Bun-specific `Bun.serve` reload bug (sentry-javascript#15148).
- I found no Bun-native OTel instrumentation. `otel-bun` and `@photon-ai/otel` are third-party and wrap fetch [U].

## 3. Function-level per-request data on Node
- V8 precise coverage works in-process through `node:inspector` `Session`: `Profiler.enable`, then `startPreciseCoverage({callCount:true, detailed:false})`, then `takePreciseCoverage`. Per the CDP spec, a take resets counters, so each call returns a per-step delta of the functions that ran. It is exact and cheap to diff [U on overhead]. <https://v8.dev/blog/javascript-code-coverage>
- `NODE_V8_COVERAGE` only writes at process exit. It gives no per-step snapshots unless the process is restarted.
- Design that needs no product code:
  - The toolkit supplies a preload module through `NODE_OPTIONS`. It reads `traceparent`/`baggage` from `http.server.request.start` (diagnostics_channel).
  - On a step-id change, or on a request to a control endpoint on a side port, it calls `takePreciseCoverage` and writes the delta for the previous step.
  - This only works for serial steps. Concurrent requests and async work get mixed into one delta.
- Profile-to-span correlation is sampling and statistical:
  - Datadog code hotspots for Node needs dd-trace-js 5.11+ and is proprietary. <https://docs.datadoghq.com/profiler/connect_traces_and_profiles/>
  - Pyroscope span profiles are documented for Java, Go and Python. I found no Node guide [U].
- Other OSS options are weak. I found no OSS library that records the functions run during a request. hud.io is closed.

## 4. Bun
- Bun's `node:inspector` types document `startPreciseCoverage` (`callCount`, `detailed`). I found no evidence that the methods work [U]. Bun v1.4 notes mention CPU profiling through `Profiler.start/stop` only. <https://bun.com/blog/bun-v1.4.md>
- `bun:jsc` has a `profile()` sampling profiler (JSC). It is sampling-based, so it can miss short calls. <https://bun.sh/reference/bun:jsc>
- `bun --inspect` speaks WebKit's inspector protocol, not V8's CDP, so Node tooling does not carry over [U].
- `bun test --coverage` is the only coverage path I found, and it is test-run only [U].

## 5. Recommendation
- **Node:** run `auto-instrumentations-node/register` with `OTEL_PROPAGATORS=tracecontext,baggage` for the span tree. Add a toolkit-owned preload that takes precise-coverage deltas per step. The product team writes no code. Validate that overhead is acceptable.
- **Bun:** `--preload` the same OTel package, but expect no http spans from `Bun.serve`. Use the toolkit preload to read headers by wrapping `Bun.serve` [U]. Test whether `Profiler.takePreciseCoverage` really works. If it does not, fall back to sampling with `bun:jsc` profile (statistical), or run the product under Node for test runs.
- **Gaps:** concurrency attribution, Bun function-level exactness, and ESM hook fragility.
