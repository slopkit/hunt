---
version: 1
slug: "crates-hunt-server-src-html-rs"
primary_target: "crates/hunt-server/src/html.rs"
related_targets: ["crates/hunt-terminal/src/html.rs","crates/hunt-server/src/overview.rs"]
---

# Hunt run viewer

Scope: the hosted run page (`hunt serve`), with the runs list, Experience Map and the local Tape pages (`hunt tape run`, `hunt tape compare`) following it. Mode: Operate.

Audience and job: a developer arriving from a merge request's Run Overview image, deciding in a minute or two whether to fix code, accept a changed Snapshot, or rerun. Constraints: server-rendered Rust strings, no build step; asciinema-player from jsDelivr for Recordings; light and dark by `prefers-color-scheme`.

## Direction contract

THESIS: The run page is a triage column ordered by urgency (new failures, changed Snapshots, Recordings, known failures, passed), refusing the category default of a flat results table with a pie chart.

OWN-WORLD: Hunt's theme: ink #0a0d14 shell band in both schemes, amber #eab308 / #795c04 for the mark and selection only, Schibsted Grotesk for UI, JetBrains Mono for ids, commands and output, square corners everywhere. The square result cell is the unit: verdict strip, history strips and the SVG all use it.

STORY: The reader sees the verdict and how many failures are new, jumps through the verdict strip, opens the evidence inline (Steps, screenshot diff modes, Recording against main) and knows what to do.

FIRST VIEWPORT: Ink shell band with the amber arrow and project nav; run head with the verdict word in its state colour, run id, branch, commit, time, then a facts line; the sticky verdict strip, one cell per Scenario and Tape; the New failures section opened beneath it.

FORM: Triage column, position 1 of 7 on the ranked list; seed key 6aaf01de.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
