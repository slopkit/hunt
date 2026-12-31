# Hosted service

`hunt serve` is the service behind the Baseline's screenshots, the Experience Map and the Run Overview. One binary, one data directory, no database. Decisions: [the hosted service ADR](adr/2026-12-03-hosted-service-storage-and-auth-adr.md). Check it end to end with `scripts/test-hosted.sh`.

## Run it

```sh
hunt serve --data /var/lib/hunt --listen 0.0.0.0:7430 \
  --project shop=$SHOP_TOKEN --viewer shop=$SHOP_VIEWER_TOKEN \
  --font /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf
```

| Option (environment) | |
|---|---|
| `--listen` (`HUNT_SERVER_LISTEN`) | default `127.0.0.1:7430`; port `0` picks a free one and prints it |
| `--data` (`HUNT_SERVER_DATA`) | default `hunt-data` |
| `--project NAME=TOKEN` (`HUNT_SERVER_PROJECTS`, comma separated) | a project and its read-write token (at least 8 characters) |
| `--viewer NAME=TOKEN` (`HUNT_SERVER_VIEWERS`) | a read-only token for the same project |
| `--projects-file FILE` | lines of `NAME TOKEN [VIEWER-TOKEN]`, `#` comments |
| `--main-branch` | the branch the Experience Map is built from, default `main` |
| `--video-days N` (`HUNT_SERVER_VIDEO_DAYS`) | delete Scenario Videos this many days after upload, default 30; `0` keeps them |
| `--font FILE` (`HUNT_SERVER_FONT`) | a font for the PNG Run Overview. System fonts are tried too |
| `--assets DIR` (`HUNT_SERVER_ASSETS`) | the pages' asset bundle (stylesheets, scripts, fonts). Default: `assets` next to the binary |

The pages are [Topcoat](https://github.com/tokio-rs/topcoat) views with SlopKit UI's Hunt theme. Their assets are a bundle written for the exact binary: the Nix package (and so the released binary) ships it as `bin/assets`. For a `cargo build`, run `scripts/bundle-assets.sh` once after building; without a bundle `hunt serve` stops and says so.

Put it behind TLS. Back up the data directory (media is only ever added; Scenario Videos expire). One server process per data directory.

## SlopKit's instance

`https://hunt-server.slopkit.dev` runs `hunt serve` for SlopKit's own projects. It is `deploy/hunt-server/` in this repository, deployed with SlopKit Push from `main` when that directory changes: the released `hunt` binary named in its `Dockerfile` (bump `HUNT_VERSION` after a release), a 20 GiB volume at `/data`, and DejaVu Sans for the PNG Run Overview.

- Projects are listed in `deploy/hunt-server/deploy.nix`, one per repository with a Hunt suite, named after the repository (`demos/api` is `demos-api`). A project missing from the list gets 401.
- Every project shares one write token, the `slopkit` group CI variable `HUNT_SERVER_TOKEN` (`HUNT_TOKEN` for `hunt run` and `hunt upload`), and one read-only token, `HUNT_SERVER_VIEWER_TOKEN`. Browse them all from `https://hunt-server.slopkit.dev/?token=<viewer token>`, or one at `/p/<project>/?token=<viewer token>`.
- A repository in [Pile](https://code.slopkit.dev) has a write token of its own, listed in `own` in `deploy.nix`, because the code of all its Threads can read it. Solomon's is the CI variable `HUNT_SERVER_SOLOMON_TOKEN` here and the secret `HUNT_TOKEN` there. The read-only token is the shared one.

## Connect a product

```toml
# hunt.toml
[server]
url = "https://hunt.example.com"
project = "shop"
# token_env = "HUNT_TOKEN"     # the token is read from this variable, never from the file
```

- `hunt run` downloads the Baseline images (the `image sha256:` entries of the committed `.snap` files) that this machine lacks, then verifies screenshots against them. Without `[server]`, or for images the service does not have, a changed screenshot fails its Step, because Hunt has nothing to compare it with; an unchanged one still matches by its hash. If the service cannot be reached, the run goes on and says so.
- `hunt run -u` (and any run that writes Snapshots) sends the new Baseline images to the service. Commit the `.snap` files; merging the MR is what accepts the change.
- With `[server]` set, `hunt run` also keeps `messages.ndjson` (Cucumber Messages) in the run's artifacts directory, for `hunt upload`.

```sh
hunt run                         # artifacts go to .hunt/runs/<run>
hunt upload                      # newest run; or `hunt upload <run>`
```

`hunt upload` sends the run's Cucumber Messages, `screens.json` and screenshots, and `map.json` when a Mapping Run wrote one (`--map FILE` names another). Branch and commit come from `CI_COMMIT_REF_NAME` / `CI_COMMIT_SHA` (or the GitHub or Pile equivalents), else from git; `--branch`, `--commit` and `--environment` override. It prints the run's URL, the Run Overview URL and a Markdown image to paste into the MR.

## Scenario Videos

`hunt run` sends a video of each Scenario that used a browser as soon as the run ends, and `hunt upload` ties them to the run, whose page plays them. They are stored here and nowhere else: not in git, not in the run's artifacts directory (which only lists their hashes in `videos.json`), not in CI artifacts. Reading one needs a token, as for screenshots. What gets recorded is in [docs/browser.md](browser.md#scenario-videos).

Videos are not part of the Baseline, so the service deletes them `--video-days` after they were uploaded. The run's page then says the video has expired. Old videos are removed when the project's next video arrives.

## The projects page

`GET /` lists the projects the reader's token opens, each with its latest run and main's last 12 results. Projects whose latest run on main failed come first, then the newest upload; projects without runs are named below. Open it with `?token=` once: the cookie it sets also opens every project on the list, so a token shared by several projects is given once. Without a valid token it answers 401 and names no project.

## Routes

All but `/healthz` and [the projects page](#the-projects-page) are under `/p/<project>/`. Reads take `Authorization: Bearer <token>` (viewer or full), or `?token=` (which sets a cookie for browsing). Writes need the full token in the header.

| Route | |
|---|---|
| `GET /` | the runs: main's recent results, filters by result and branch |
| `PUT media/<sha256>` | store a screenshot or a Recording (`.cast`); the bytes must hash to the name. `HEAD` and `GET` read it |
| `PUT videos/<sha256>` | store a Scenario Video (MP4, at most 256 MiB). `GET` answers byte ranges, so players can seek |
| `PUT runs/<id>` | upload a run (JSON: `run_id`, `branch`, `commit`, `messages`, `screens`, `videos`, `tapes`, `map`); 409 while its media is missing |
| `GET runs` | JSON list, `?branch=` filters |
| `GET runs/<id>` | the run's page; `runs/<id>/run.json` is the record, `runs/<id>/map.json` the uploaded Mapping Run map |
| `GET runs/<id>/tapes/<n>` | one Tape run with its Recording; `.../compare` lines it up against main's (an Aligned Comparison) |
| `GET map`, `GET map.json` | the Experience Map; `?branch=` builds it from another branch |
| `GET runs/<id>/overview.svg`, `overview.png` | the Run Overview. No token: the run id is the capability |
| `GET /healthz` | `ok` |

## A run against main

`hunt upload` sends the run's Scenarios, Screens and Tape runs (`tapes/*/result.json` and their Recordings). The run's page reads it against the main branch's earlier runs (up to 20):

- **New failure**: failed here, and the latest earlier main run that ran it passed it, or no main run ran it. The page leads with these.
- **Known failure**: failed here and in that main run, so the branch did not cause it.
- **Flaky**: across its main history and this run, its result flipped at least twice. Each row shows that history as a strip of cells.
- **Changed Snapshots**: main's Baseline next to this run's image, with Swipe, Onion skin and Pixels (every differing pixel in red).
- **Recordings that differ**: a Tape's Recording compared with the same Tape's latest Recording on main; the comparison page steps through the differences with `n` and `p`.

## The Experience Map

Built on every read from the newest 50 runs on the main branch, so a run limited by `--tags` does not hide the Screens it skipped.

- **Nodes**: Screens, each with its Screen States. A node shows the latest screenshot, its result (failed when its Scenario failed or its screenshot was a mismatch), the Scenarios that reach it, and the run it was last seen in.
- **Edges**: for every Scenario, consecutive Screens reached are joined. The label is the Action Steps between them (for example `I sign up as "Ada"`), and an edge counts the runs that took it.
- **Function Coverage**: when a run's `map.json` is uploaded, the newest one annotates matching nodes (`nodes[].{screen,state|id,coverage}`) and edges (`edges[].{from,to,coverage}`). Anything else in the file is kept but ignored. `hunt run --map` writes coverage as `service -> file -> functions` ([docs/mapping.md](mapping.md)); the page shows it as functions per service. Without it the map has no coverage and says so.

## The Run Overview

One image per run: the run's id, branch, commit and result; a cell per Scenario and Tape; Scenarios passed, new failures, failures also on main, flaky ones, Tapes passed, Screens reached and Snapshots changed; the new failures and then the known ones with their failing Step or expectation; Recordings that differ from main; and, for up to five Snapshots that changed, the Baseline's image (the latest on the main branch before this run) next to the run's. Screenshots that are new show "new Snapshot".

Outside its card the image is transparent, and the card's colours follow `prefers-color-scheme`, so it reads on GitLab's light and dark themes. The PNG is the light card.

```md
![Run Overview](https://hunt.example.com/p/shop/runs/<run>/overview.svg)
```

The SVG embeds its thumbnails and works anywhere an image can be linked. The PNG (`overview.png`, twice the size) is for places that do not render SVG. It needs a font on the server; without one it answers 501.
