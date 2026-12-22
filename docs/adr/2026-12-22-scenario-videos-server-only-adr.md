# ADR: Scenario Videos are kept on the hosted service only, and expire

**Status:** Accepted  
**Date:** 2026-12-22  
**Deciders:** SlopKit maintainers  

## Context

A Tape leaves a Recording, but a browser Scenario left only the screenshots of the Screens it declared. A reviewer, who may be checking an agent's work without having read its code, could not see what happened between two Screens. Videos are large, change on every run and can show data that a Screen's `mask` hides.

## Decision

- **`hunt run` records every Scenario that opens a browser**, when a hosted service and its token are configured. The Browser Adapter does it with `agent-browser record`. `[browser] video = false` turns it off. Explorations are not recorded.
- **The hosted service has the only copy.** Hunt records to a private temporary directory, uploads when the run ends and deletes the directory, even when the upload fails. Without a service nothing is recorded. The run's artifacts directory gets `videos.json`: Scenario ids and hashes.
- **Videos are sent by `hunt run`, not `hunt upload`.** CI keeps the artifacts directory as job artifacts, so a file waiting there for `hunt upload` would be stored twice.
- **Videos expire.** They live beside media, content-addressed and per project, but outside it: media is never deleted because a Baseline may name it, and no Baseline names a video. The service deletes them after `--video-days` (30).
- **A run never waits on or fails for a video.** A missing `ffmpeg`, an older service or a failed upload is one line on stderr, and a run that names an expired or missing video is still accepted.

## Alternatives considered

- **Keep videos in the artifacts directory.** Simple, and it puts them in every developer's checkout and every CI job's artifacts. **Rejected.**
- **Record only failures.** Saves space, but nothing is known to have failed until it has been recorded, and a passing run is what a reviewer watches to check new behavior. **Rejected.**
- **Show videos in the Run Overview.** The Overview is public by run id; videos show far more than its thumbnails. **Rejected.**

## Consequences

- A run that is recorded but never uploaded leaves videos on the service that no run page shows, until they expire.
- Recording costs CPU for encoding on the machine that runs the browser.
