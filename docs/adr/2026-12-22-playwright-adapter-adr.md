# ADR: Playwright is the second Browser Adapter, run from the project's own install

**Status:** Accepted  
**Date:** 2026-12-22  
**Deciders:** SlopKit maintainers  

## Context

agent-browser was the only Browser Adapter, so Hunt could test in Chrome only. Playwright drives Chromium, Firefox and WebKit, but it is a Node.js library and Hunt's core is a Rust binary.

## Decision

- **One Node.js process per run.** The core starts `node` with an adapter script it carries inside the binary and exchanges one JSON message per line. A Scenario is a browser context, so Scenarios stay isolated and share one browser.
- **The project supplies Playwright.** The script loads `playwright` from the directory of `hunt.toml`, so the product picks the version and installs its browsers the usual way. Hunt ships neither.
- **The commands are agent-browser's.** Everything above `Browser::exec` (targets, masks, Screens, videos, headers) is shared, and `examples/browser` runs every call on both Adapters.
- **Screenshots are compared in a blank page** with agent-browser's threshold, so neither the project nor the core needs an image library.

## Alternatives considered

- **Drive Playwright from the Step Host.** It would run in the product's JavaScript runtime, which can be Bun or Deno, and the core would lose control of sessions and artifacts. **Rejected.**
- **Speak CDP from the core.** One dependency less, but no Firefox or WebKit. **Not now.**

## Consequences

- Baseline screenshots and accessibility snapshots belong to one Adapter and engine. Switching means accepting a new Baseline.
- Playwright needs Node.js even when Steps run on Bun or Deno.
