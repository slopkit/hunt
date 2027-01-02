# ADR: `hunt select` decides by line, by name, and by what earlier runs found

**Status:** Accepted  
**Date:** 2027-01-02  
**Deciders:** SlopKit maintainers  

## Context

[The first rules](./2026-12-03-agent-selection-fallbacks-adr.md) compared changed lines with the functions that Scenarios ran, and played everything when a file was shared. With the browser's code in the Index, every Scenario has the main script and the main stylesheet, so that rule played everything for almost every change to the UI. Of Solomon's last 40 merges, one would have played less than the whole suite.

Hunt also runs on every push now. Most pushes change a small part of what the push before did, and playing the same Scenarios again shows nobody anything new.

## Decision

- **Each changed line is looked up by itself.** A line in a function or style rule is for the Scenarios that ran it. That a file is shared only counts when a line says nothing more.
- **Code outside functions is looked up by its name.** For a constant, a table of texts, a class in a stylesheet or a column in a query, Hunt reads the repository at the indexed commit, finds where the name is used, and takes the Scenarios that run there, through further constants if need be. When a name is a common word, what it stands in is looked up in its place.
- **What is new and has a new name is harmless.** The line that uses it is in the same change and is looked up.
- **It reads text, not syntax trees.** One small reader tells code, quotes and comments apart for JavaScript, TypeScript and Rust. When it cannot place a line, the old rule holds: everything plays.
- **A pass holds until something the Scenario uses changes.** For each earlier run Hunt makes the same decision for the change since its commit. Those not in it, and passed then, are not played. A failure never holds.
- **Code that runs when the product starts concerns everyone.** It is recorded apart, as `startup`.

## Alternatives considered

- **A parser for each language** (tree-sitter). Exact declarations, but uses would still be found by name, and it adds megabytes and a list of languages to the download. **Rejected** until text proves too weak.
- **Ask the TypeScript compiler who uses a name.** Exact for one language, slow, and it needs the product's dependencies of an older commit. **Rejected.**
- **Play what is shared only at night.** Misses regressions in the code that matters most. **Rejected.**
- **Keep results by a hash of every file a Scenario loaded.** The main script is loaded by all, so nothing would ever hold. **Rejected.**

## Consequences

- Of the same 40 merges, 16 play less than the whole suite, between 18 and 157 of 164 Scenarios. The rest change the database's tables, hooks of the Steps, or code that every page runs.
- Names that a program puts together while it runs are not found as uses. What they belong to is usually used as a whole, and the nightly run plays everything.
- The clone must have the indexed commit. In a shallow clone without it, everything plays.
- A selection reads all source files once: about one second for Solomon.
