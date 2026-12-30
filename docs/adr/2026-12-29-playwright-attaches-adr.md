# ADR: Steps reach the engine through Playwright, attached to agent-browser's Chrome

**Status:** Accepted  
**Date:** 2026-12-29  
**Deciders:** SlopKit maintainers  

## Context

[The browser API ADR](2026-12-01-hunt-browser-api-agent-browser-first-adr.md) says that a Step may reach the raw engine object, but there was no way to. Pile's browser tests need frames, changed answers, console errors, and locators that see into shadow roots. Hunt's browser API is small on purpose and has none of them.

## Decision

- `ctx.browser.playwright()` returns the Playwright `Page` of the tab that `ctx.browser` acts on. The Step Host connects to the DevTools address of the Scenario's Chrome, and finds the tab by its target id.
- **The project supplies Playwright**, as for the Playwright Adapter. The SDK declares no type for the page, so a project without Playwright needs none.
- **Hunt keeps the browser.** It opens and closes it, sets its headers, and takes Screens and videos. Playwright only connects and disconnects.
- **What two connections would fight over is Hunt's to set.** Playwright puts its own color scheme on a page when it connects, so `ctx.browser.emulate()` tells both.
- With the Playwright Adapter the call fails and says why: its pages live in another process, and Playwright cannot hand a page over.

## Alternatives considered

- **Grow the browser API** by frames, routes, console and the rest. It would become a second Playwright, and every Adapter would have to follow. **Rejected.**
- **Let Steps start a browser of their own.** Hunt would not see it: no Screens, no videos, no trace headers. **Rejected.**
- **Return the DevTools address only.** Every project would write the same code to connect, find the tab and keep the color scheme. **Rejected.**

## Consequences

- Steps that use it are tied to agent-browser with Chrome, and to Node.js.
- Where the browser runs elsewhere, its DevTools address has to be reachable from the Step Host.
