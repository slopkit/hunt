# Auto-instrumentation for Step -> server-side code mapping (Rust + language-agnostic)

Date: 2026-12-01. Goal: per Step (traceparent + baggage: scenario id, step id), learn which functions/files the server executed, with no product-team instrumentation code, so a code diff can select tests.
Legend: [V] verified from a fetched/searched source this session; [U] unverified / from memory or inference.

## 1. hud.io
- Product [V]: "runtime code sensor" that attaches production context to PRs (review policy, risk, fast-track low-risk PRs, "Agentic Rollout" auto-rollback via CD). Sensor counts every call to every function, learns per-function baselines on a separate thread with bounded buffers; on error/spike captures call graph, request URI/params, exception + stack. PII scrubbing. Self-disables on anomalies. (hud.io home)
- Delivery [V]: in-process SDK (`npm install hud-sdk`, `pip install hud-sdk`) plus a separate MCP server. Not eBPF. One init line is still a source change, but not per-function instrumentation.
- Languages [V]: Node.js >= 16 and Python >= 3.8; Java/C# "coming soon" (docs FAQ). No Rust, no Bun mentioned [U for Bun].
- Pricing [V-partial]: no list prices; AWS Marketplace contract pricing; enterprise add-ons (hybrid deployment, SSO) on pricing page. "Hybrid deployment" suggests a partly self-hosted option [U]; "Sensor runs in your pod" per home page. Closed-source SaaS.
- Verdict: inspiration only. Wrong problem shape (production risk, not test selection), no Rust, no documented per-request function API, and no way to key data to our baggage [U]. Worth reading docs.hud.io for the per-function "call counting + bounded buffer" design, which is exactly what we want in a Node SDK.

## 2. Language-agnostic eBPF options

### OpenTelemetry eBPF Instrumentation (OBI, ex Beyla) [V unless noted]
- Reads incoming W3C `traceparent` automatically; outgoing propagation off by default (`OTEL_EBPF_BPF_CONTEXT_PROPAGATION=all`). Docs do not mention baggage [V: absent] -> baggage-based scenario/step ids probably not captured; step id would need to be carried in traceparent's trace-id (we can mint trace-id = hash(scenario, step) [U idea, works with any tracer]).
- Output granularity: HTTP/gRPC/SQL/Redis/Kafka etc. spans with route, status. NO function-level info. Rust is listed as supported language for protocol-level tracing (OpenTelemetry docs feature list) but this is network-level; Rust gets no goroutine-style library propagation (Go only).
- Privileges: network-level needs DaemonSet, hostNetwork, hostPID, host cgroup mount, CAP_NET_ADMIN (not full privileged). Kernel 5.17+ for header parsing (RHEL 9.2 backport). HTTPS: only OBI-to-OBI propagation works; TLS inspection uses uprobes on OpenSSL etc [U for Rust rustls: likely not supported, verify].
- Value for us: confirms "which endpoint a Step hit" (route-level mapping), nothing finer.

### Odigos [V-partial]
- eBPF/agent-based auto-instrumentation for Java, Python, .NET, Node.js, Go; Rust not listed (results from forks/third-party; check official docs). Output is OTel spans, not functions.

### Pixie / Coroot [U]
- Pixie: eBPF capture of HTTP/SQL/gRPC bodies in k8s, PxL scripts; protocol-level only, no function trace. Coroot: eBPF + OBI-style tracing + continuous profiling (Pyroscope-based) [U]. No per-request function sets.

### Continuous profiling (Parca, Pyroscope, OTel eBPF profiler)
- OTel eBPF profiler (donated by Elastic; Profiles signal public alpha announced Mar 2026 [V via opentelemetry.io blog], GA target Q3 2026 unconfirmed). Whole-system, unwinds native code without frame pointers (.eh_frame / DWARF-derived tables) [V-partial].
- Rust symbolization: OpenObserve docs say host-side symbols for C/C++/Rust not resolved by otelcol-ebpf-profiler; PR #1388 (on-host .symtab reader) pending as of source date [V-partial, recheck]. Workaround: unstripped release binary (`strip = false`) + symbolize server-side/offline (we control the binary, so we can always symbolize ourselves).
- Trace/span linking: Pyroscope "span profiles" use `span_id` label per sample, set by in-process client packages (Go, Java, Ruby, .NET, Python) [V]. No Rust or Node package listed [V: absent]. eBPF profilers cannot read span ids from app memory generically; the OTel eBPF profiler has some trace-context support for specific runtimes via a custom-labels/thread-local mechanism [U, verify]. Grafana notes span profiles useless for spans < ~20 ms and I/O-bound spans [V]. Sampling (typically 19-100 Hz) means short Steps will miss most functions: statistical, NOT complete.
- Alternative correlation without span ids: time-window + pid/tid. A Step runs sequentially against an isolated test env, so profile samples in [t_start, t_end] for the product's pids are attributable to the Step (works only if tests run serially per service, or per-request tid is correlated with request thread, [U]).
- Grafana Alloy: collector that can run `pyroscope.ebpf` (and OBI integration) [U]; same limits as above.

### Commercial zero-code for Rust [V-partial]
- Datadog: Rust SDK in preview, no automatic instrumentation; uses OTel API (`datadog-opentelemetry`). Dynatrace: OTel manual only; "automatic instrumentation: No" for Rust. Elastic: OTel manual [U]. Conclusion: no vendor offers zero-code function-level Rust tracing.

## 3. Rust specifically
1. **uprobes on symbols (BPF, no source change)**: Rust symbols are retained in non-stripped binaries (legacy `_ZN...17h<hash>E` or v0 mangling). `bpftrace`/`perf probe`/`bcc`/`retis` can attach uprobes to every function or a regex set [U-practical, standard Linux mechanism]. Pros: no rebuild (keep debuginfo/symbols). Cons: inlining removes functions (release builds inline heavily; the set you see is incomplete, and the missing ones are exactly the small helpers you rarely care about); uprobe cost is ~1-3 us per hit via trap, can be 10-100x slowdown on hot functions, so probe only a filtered set (crate's own workspace functions, not std/deps); async fns compile to state machines whose `poll` is what gets called; per-request attribution requires reading the request context (tid -> request mapping), which is hard under tokio work-stealing (a request moves between threads). Needs root/CAP_BPF+CAP_PERFMON+hostPID. Verdict: feasible for filtered coarse sets, fragile for async.
2. **`-C instrument-coverage` (source-based coverage, LLVM)** [V: exists, counters written to .profraw at exit]: gives exact region/function hit counters, no source changes, only build flags (stable `-C instrument-coverage`; needs profiler runtime). Per-request: the LLVM runtime exposes `__llvm_profile_reset_counters()` and `__llvm_profile_write_file()` / `__llvm_profile_get_size_for_buffer` [U, C API of compiler-rt; Rust links it via profiler_builtins]. A tiny sidecar-free approach: product's test build includes a ~20-line debug endpoint or a `LD_PRELOAD`/signal handler that resets and dumps counters at Step boundaries. This is a build-level change but zero application code if provided by a shared crate/preload, which we own. Precision: exact (region/branch/line), the best per-step precision. Limits: counters are global, not per-request: valid only if Steps run serially against the instance (our e2e usually does; concurrent traffic pollutes). Overhead: typically 10-50% CPU on hot paths with atomic counters option more [U]; fine for a test build, not production. Test-env build only, needs a separate build artifact. Map result via `llvm-cov export` + `llvm-profdata` to files/functions; ties directly to diffs (lines!).
3. **`tracing` crate auto-instrumentation**: `#[instrument]` is a manual proc macro per function [V-common knowledge]; no zero-code mode. OTel Rust: traces/metrics stable-ish, no auto-instrumentation agent [U-recent; V for Datadog/Dynatrace statements above]. Many Rust products already use `tracing`; `tracing-opentelemetry` + a subscriber layer could record span names (a function-level proxy) for already-annotated code, free for us. Partial coverage only.
4. **Compile-time function hooks**: `-Z instrument-mcount` (nightly; calls `mcount`, needs `-C force-frame-pointers`) gives every function entry callback [U: flag exists, check current status]; LLVM `-C llvm-args=-sanitizer-coverage-level=...`/`-C passes=sancov-module` with `-C llvm-args=-sanitizer-coverage-trace-pc-guard` (the libFuzzer/AFL mechanism) gives per-edge/function callbacks `__sanitizer_cov_trace_pc_guard` [U-practical, used by cargo-fuzz]; XRay (`-Z instrument-xray`, nightly [U]) gives function entry/exit with timestamps and a runtime-toggleable patch: low overhead when off. All need nightly or special flags, but zero source change. Callback can read a thread-local "current request id" only if something sets it; coverage-style global reset per Step is the realistic path.
5. **Sampling profilers with span context**: `pprof-rs` / `tracing-flame` need in-process code; `perf record` / eBPF profilers need no code but are statistical (see above).
6. **Rust test-time alternative: LLVM coverage on integration run, aggregated per Step** is the same as #2 and is the well-trodden technique used by "test impact analysis" tools (e.g. Launchable-style, Microsoft TIA, pytest-testmon for Python, Jest `--findRelatedTests`) [U for exact products].

## 4. Comparison (per-request functions touched)

| Approach | Precision | Overhead | Effort | Privileges / k8s | Rust | Multi-lang |
|---|---|---|---|---|---|---|
| OBI | endpoint/route only | low | low (DaemonSet) | CAP_NET_ADMIN, hostPID, kernel 5.17+ | yes (L7 only) | yes |
| eBPF profiler (OTel/Parca/Pyroscope) | statistical, misses short Steps, symbol caveats | ~1% | medium | privileged DaemonSet, hostPID | yes, with unstripped binary | yes |
| uprobe filtered | exact for non-inlined filtered fns | medium-high on hot fns | high (tooling, async) | root / CAP_BPF+PERFMON | fragile | yes (native/JIT differently) |
| instrument-coverage + reset/dump per Step | exact (lines/regions) | 10-50% [U] | medium (test build + dump hook) | none (just a debug endpoint or signal) | yes, stable flag | LLVM langs (C/C++, Swift); Go has `-cover` runtime dumps [U], Node has V8 coverage (other agent) |
| `-Z` sancov/xray/mcount | exact entry-level | low-medium | medium-high (nightly) | none | nightly only | C/C++ similar |
| tracing spans (existing) | only annotated fns | low | none | none | partial | n/a |
| Hud-like SDK | exact function counts | low | n/a | none | no Rust | Node/Py only |

## Recommendation
**Rust**: primary = coverage-instrumented test build (`RUSTFLAGS=-C instrument-coverage`, release-ish profile) with a small shared "slopkit-cov" mechanism owned by us (LD_PRELOAD shim or a tiny crate they add as a dev dependency/feature flag, ideally optional) exposing reset/dump at Step boundaries; run Steps serially per instance; export per-Step function+file+line sets via `llvm-cov export`; store Step -> {files, functions}. This is the only zero-instrumentation-code approach with exact, diff-mappable results. Pragmatic prototype: a spike (1-2 days) on one Rust service: confirm counter reset/dump from a SIGUSR or HTTP hook works with tokio multi-thread, measure overhead.
**Language-agnostic baseline**: OBI for Step -> endpoint (route) mapping (cheap, no code), with traceparent-encoded step ids if baggage is unsupported. Optional eBPF profiler for coarse function hot-set on long Steps, unstripped binaries. Fall back to endpoint-level selection (route -> handler files via static analysis, e.g. axum/actix route tables) if coverage builds are refused.
**Not recommended**: Hud (no Rust), Odigos/Datadog/Dynatrace for Rust (no zero-code), uprobes as primary.

## Open risks
- Concurrency: global coverage counters cannot isolate overlapping requests; need serial Steps or per-test instance. Background tasks pollute counters (cron, health checks); subtract a baseline run.
- Instrumented build differs from deployed binary (inlining/opt level); separate artifact required, k3s e2e VM must deploy it.
- Counter reset API availability through Rust's profiler_builtins is not verified [U]; test early.
- OBI baggage support unverified; HTTPS/rustls handling for Rust unverified.
- OTel eBPF profiler Rust symbolization status and Profiles GA timeline changing quickly; recheck.
- Coverage is over-inclusive (startup/shared middleware hit by every Step): need weighting/IDF-like filtering, or intersect with diff by function-level and rank.
- Hud/OBI details came from marketing pages and search snippets; nothing was run.

## Sources
- https://www.hud.io/ ; https://docs.hud.io/docs/faq ; https://pypi.org/project/hud-sdk/ ; https://www.hud.io/pricing
- https://opentelemetry.io/docs/zero-code/obi/ ; https://opentelemetry.io/docs/zero-code/obi/distributed-traces/
- https://grafana.com/docs/pyroscope/next/configure-client/trace-span-profiles
- https://opentelemetry.io/blog/2026/profiles-alpha ; https://openobserve.ai/docs/ingestion/profiles/ebpf/
- https://doc.rust-lang.org/rustc/instrument-coverage.html
- https://docs.datadoghq.com/tracing/trace_collection/automatic_instrumentation/dd_libraries/rust ; https://docs.dynatrace.com/docs/ingest-from/opentelemetry/walkthroughs/rust
