# ADR: Clock Shifts move the browser's pages by replacing `Date`

**Status:** Accepted  
**Date:** 2026-12-22  
**Deciders:** SlopKit maintainers  

## Context

A Clock Shift is meant to move every part of a Controlled Environment, but pages kept real time: a countdown rendered in the browser disagreed with the shifted server.

## Decision

- **Hunt replaces `Date` and the default date of `Intl.DateTimeFormat`** in every document before the page's own scripts, and updates running pages. Timers and `performance.now()` run on, as they do under Jetlag.
- **`browser` joins every Clock Shift but is not enough for one.** Without a driver for the product, `ctx.clock` still fails.
- **agent-browser takes page scripts only at launch**, so Hunt opens a second DevTools connection to the same browser the first time a Scenario touches the clock, attaches to every tab, frame and worker, and holds new ones until they have the clock. Playwright's own init scripts do the same there.

## Alternatives considered

- **Playwright's `page.clock`.** It also fakes timers, and only one Adapter has it. **Rejected.**
- **Jetlag on the browser process.** It moves the wall clock of the whole browser, including certificate checks and cookies, needs ptrace on the Browser Host, and Chrome runs many processes. **Rejected.**

## Consequences

- The browser's own bookkeeping (cookie expiry, HTTP cache, TLS) stays on real time.
- Under Playwright a worker gets the clock just after it starts, not before.
