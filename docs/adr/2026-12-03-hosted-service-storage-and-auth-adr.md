# ADR: Hosted service: a file store, per-project content-addressed media, project tokens

**Status:** Accepted  
**Date:** 2026-12-03  
**Deciders:** SlopKit maintainers  

## Context

The Snapshots ADR keeps text Snapshots in git and screenshots in "the hosted service", referenced by hash. Until now screenshots lived in `.hunt/media`, so any other machine reported a changed screenshot as "unverified". The service also has to turn runs into an Experience Map and a Run Overview, and it must be easy for a team to run for itself.

## Decision

- **One binary, no database.** `hunt serve` (also `hunt-server`) is an axum server over a data directory: `projects/<project>/media/<sha256>.png` and `projects/<project>/runs/<id>/{run.json,messages.ndjson,map.json}`. Writes are atomic (temp file and rename). Run records are cached in memory and reloaded from disk on start. This is enough for a team; if one run directory per upload ever becomes too many, the store behind `Store` can move to SQLite without changing the API.
- **Media is content-addressed and per project.** `PUT /p/<project>/media/<sha256>` is accepted only when the bytes hash to the name, so uploads are idempotent and cannot overwrite. Media is not shared between projects, so knowing a hash proves nothing about another project's screenshots. Media is never deleted by the service: every commit's Baseline must stay reachable (see the Snapshots ADR).
- **The client uploads media first, then the run.** `PUT /p/<project>/runs/<id>` is refused (409) while it names media the service lacks, so a stored run never points at a missing image.
- **The Baseline stays in git.** The service never decides what the Baseline is. `hunt run` reads the committed `.snap` files, downloads the images they name that the machine lacks, and verifies against them. A run that writes or updates Snapshots (`-u`), and `hunt upload`, push the images the service lacks. Images the service does not have stay "unverified". (Since 2026-12-22 an unverified screenshot fails its Step: a run must not pass on a change nobody could look at.)
- **The Experience Map is built on read** from the newest 50 runs on the main branch (default `main`, configurable). Each Screen State shows its latest screenshot and result. Edges are the paths between consecutive Screens of a Scenario, labelled by the Action Steps between them. A Mapping Run's `map.json`, when uploaded, only adds Function Coverage; its shape is read loosely, and the map is complete without it.
- **Authentication is a bearer token per project**, given to the server with `--project NAME=TOKEN` (or a file or `HUNT_SERVER_PROJECTS`) and to Hunt through an environment variable named by `[server] token_env` (default `HUNT_TOKEN`). The token is never in `hunt.toml`. A project can have a second, read-only viewer token for people who browse. Reads also accept the token as `?token=`, which sets a cookie scoped to the project, so a browser session works. (Since 2026-12-28 `/` lists the projects a token opens. Its cookie covers the whole service, because one token may open several projects; it still only reads.) Writes accept only the `Authorization` header. Tokens are compared in constant time. There are no accounts; the service sits behind the team's TLS terminator.
- **The Run Overview is public by run id.** `/p/<project>/runs/<id>/overview.svg` (and `.png`) needs no token, because merge request pages load images without credentials. The run id (64 random bits from the client) is the capability. The image embeds its own downscaled thumbnails and is served with a restrictive Content-Security-Policy, so it exposes the run's numbers, Scenario names and changed Screens to anyone with the link, and nothing else. Teams that cannot accept that attach the PNG to the merge request instead.
- **SVG is the primary image; PNG is optional.** The SVG is drawn directly. The PNG is rendered with resvg, which needs a font: `--font FILE` or the system fonts. Without one the PNG route answers 501.

## Alternatives considered

- **SQLite or Postgres for runs.** More moving parts to self-host; the data is a few files per run. **Rejected for now.**
- **S3-style object storage for media.** Useful at scale, but it would make the single-binary service depend on another service. A later `Store` backend. **Not now.**
- **Media shared across projects (global dedup).** Saves disk and leaks existence of screenshots between tenants. **Rejected.**
- **Tokens on every image URL, including the Overview.** Merge request pages could not show it. **Rejected.**
- **Approving the Baseline in the service.** Already rejected by the Snapshots ADR.

## Consequences

- Anyone with a project token can write any run to that project. Only runs on the Reference Environment should upload from `main`; that rule belongs to CI, as the Snapshots ADR says.
- A run id leaked in a public merge request exposes that run's Overview. Rotate by re-uploading under a new id.
- The in-memory run cache means two server processes must not share one data directory.
