# ADR: Hunt records the browser's code itself, and takes what Sensors send

**Status:** Accepted  
**Date:** 2027-01-02  
**Deciders:** SlopKit maintainers  

## Context

A Mapping Run knew what a server ran for each Step, from Stalker by way of rat. Most changes to a product's UI are in scripts and stylesheets that only the browser runs, so for those the Index knew nothing and every change played the whole suite. And rat is one more service to run: in a Check it would be started for one run and thrown away.

## Decision

- **Hunt asks Chromium.** During a Mapping Run it has a DevTools connection of its own to each Scenario's browser, next to the Adapter's. Chromium counts calls of functions (`Profiler`, precise coverage) and uses of style rules (`CSS`, rule usage); `Network` says which pictures and fonts a page loaded. The product needs no build for it and no script in its pages.
- **A page is read before it is left.** Counts are gone when a tab moves to another page, and a navigation that has started cannot be held. So every page stops in `beforeunload`, from a world of its own that the product cannot see, until Hunt has read it. While a Step goes on, pages are also read twice a second, for workers and for tabs that close by themselves.
- **Files are found by source map, by their exact text, or else by address.** Lines are only kept when the text is the very one in the repository. Otherwise the file counts as a whole, which plays too much and never too little.
- **The map has an outline:** the lines of every function that is known, whether it ran or not. Without it a changed line that no Scenario ran could be a function that nothing runs, or code outside functions that everything needs.
- **Hunt takes Function Coverage directly** when no rat is named. It listens on a free port, names it in `STALKER_ENDPOINT` for the Step Hosts, and understands the two requests that Stalker's Sensors send. With a rat named, it is asked as before.

## Alternatives considered

- **Instrument the product's build** (Istanbul and the like). Every product would need a second build and its own setup, and the tested product would not be the one that ships. **Rejected.**
- **A Stalker Sensor in the page.** A script cannot ask the browser for coverage, so it would have to be the same instrumented build. **Rejected.**
- **rat in every Check.** It is a Bun program with DuckDB, it is not a cram release, and it writes each record to disk before it answers. Hunt needs the records once, a moment later. **Rejected** for runs that start their own servers; it stays for Environments that have a rat.
- **Read coverage only when a Step ends.** Loses everything a click ran right before the next page opened, which is most of what forms do. **Rejected.**

## Consequences

- Only Chromium through agent-browser records this. With the Playwright Adapter on another engine the map has servers only.
- A product that bundles or minifies has to serve source maps in the build that the Mapping Run plays.
- A Scenario whose pages could not all be read is marked `incomplete`, and every change plays it.
- `map.json` of a suite with 164 Scenarios has 14 MB. So Screens and transitions carry only totals, and the Hosted Service reads only those for the Experience Map.
- This changes [one Worker](./2026-12-03-mapping-runs-one-worker-adr.md): `[mapping] workers` may be raised when every Scenario has a server of its own.
