# ADR: Merge request selection is deterministic, index-based and falls back to the full suite

**Status:** Accepted  
**Date:** 2026-12-03  
**Deciders:** SlopKit maintainers  

## Context

The Mapping Runs ADR says a CI agent picks Scenarios from a code diff using the latest Step to function/file index, `@smoke` always runs and a nightly full run backstops the selection. A wrong selection that is too small hides a regression; one that is too big only costs time. Hunt also has to work before any Mapping Run exists, and the index comes from a product's Stalker data that can be stale, partial or missing.

## Decision

- **`hunt select` is deterministic.** It maps the changed files (and, with function lines in the index, the changed line ranges) to Scenarios. An "agent" is a CI job deciding; an LLM is an optional hook (`--agent-cmd`) that can add or remove Scenarios from the result, never remove `@smoke`, and is ignored when it fails.
- **Under-selection is the failure to avoid, so uncertainty runs everything.** The run falls back to the full suite when: code changed and there is no index; more than a threshold (default 0) of changed files are not in the index; a changed file is mapped by more than half of the Scenarios (shared code, only in an index of at least four Scenarios); or a Step definition, `hunt.toml` or a configured `--full-on` file changed.
- **Documentation-like files are ignored** (`*.md`, `docs/**`, and the like) so they do not force full runs. Scenarios the index has never seen run, and a changed `.feature` file selects its Scenarios.
- **Scenarios are keyed by feature path and name**, not by line, so the index survives edits to a `.feature` file. A path suffix match tolerates different checkout roots.
- **The index is read from, in order,** an explicit file, `.hunt/index.json` (a Mapping Run job's artifact), or the newest main-branch run at the Hosted Service whose `map.json` is readable as an index. A Mapping Run's `map.json` is read as it is; a simpler hand-written `index.json` is accepted too. The Hosted Service stores nothing new for this.
- **Main and nightly pipelines run the full suite.** Only the merge request job selects. Main-branch runs are what the Experience Map and Run Overview compare against, and a partial run would hide Screens.
- **The component is one file** with jobs switched by inputs, so a product has a single `include`.

## Alternatives considered

- **Select by Step or Scenario tags the product maintains by hand.** Always stale. Rejected as the default; `-t` still works with `run_args`.
- **Fall back per Scenario instead of per run** (run the Scenarios whose files are unmapped). There is no such mapping for a file the index has never seen. Rejected.
- **A selection service in the Hosted Service.** The index is a file; one more server API for a pure function of three inputs. Rejected.
- **LLM-first selection.** Non-reproducible and costly on every merge request. Kept as a hook.

## Consequences

- Early on, when indexes are thin, many merge requests run the full suite; that is the intended price of never trusting a missing index. Teams tune `unmapped_threshold` and `shared_ratio`.
- A change that no file records (environment configuration, a dependency bump in a lock file that is not mapped) falls under the "unmapped" fallback or waits for the nightly run, depending on the threshold.
- The index's paths must be repository-relative; services with another root need `--service-prefix`.
