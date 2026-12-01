# ADR: Hunt's own browser API, with agent-browser as the only v1 Browser Adapter

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Playwright is the obvious default, but tying Steps to one engine makes the toolkit depend on that engine. Agents already drive browsers through agent-browser, which is a Rig layer.

## Decision

Steps code against Hunt's own small browser API: open, find by role, text or label, click, fill, read data, screenshot, accessibility tree, network capture. A **Browser Adapter** implements the API. A Step may reach the raw engine object, which then ties it to that Adapter. Where the browser runs (the **Browser Host**: local, container, remote grid) is configured separately from the Adapter.

v1 ships one Adapter, **agent-browser**, and uses whatever it supports. Capability declarations and matching are deferred until a second Adapter exists (see ROADMAP).

## Alternatives considered

- **Engine-native Steps**, written straight against each engine. Shared Step packs would need one implementation per Adapter. **Rejected.**
- **WebDriver BiDi as the API.** Too low level for Step authors, and agent-browser doesn't speak it. **Rejected.**
- **Playwright first.** It is richer (video, tracing, clock, WebKit), but it isn't what our agents use. **Deferred.**

## Consequences

- Features agent-browser lacks are simply unavailable in v1. Unverified: small per-Scenario video, browser clock control, Web Vitals.
- The API has to stay small enough that later Adapters can implement it.
