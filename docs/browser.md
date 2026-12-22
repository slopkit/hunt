# Browser API and the agent-browser Adapter

Steps use `ctx.browser` (`packages/hunt/src/browser.ts`). Each call becomes a `browser.*` request to the hunt core, and the core's **Browser Adapter** carries it out. v1 has one Adapter, [agent-browser](https://github.com/vercel-labs/agent-browser) (see the [ADR](adr/2026-12-01-hunt-browser-api-agent-browser-first-adr.md)).

| SDK | agent-browser |
|---|---|
| `open(url)` | `open <url>` |
| `click(t)`, `fill(t, v)` | `click <css>` or `find role\|label\|text\|placeholder\|testid <value> click\|fill [--name]` |
| `text(t)`, `url()` | `get text <css>` / `find … text`, `get url` |
| `waitFor({text\|url\|css})` | `wait --text`, `wait --url`, `wait <css>` |
| `press(key)`, `eval(js)`, `snapshot()` | `press`, `eval`, `snapshot` |
| `screenshot({name, full})` | `screenshot <artifacts>/<run>/<scenario>/<name>.png` |
| `vitals()`, `a11y()` | `vitals --json`, `a11y --json` |

Targets: a CSS string, or `{ role, name? }`, `{ label }`, `{ text }`, `{ placeholder }`, `{ testid }`, `{ css }`.

## Sessions and trace context

- Every Scenario run gets its own agent-browser session (`hunt-<run>-<trace>`): an isolated browser with its own cookies and tabs. It is opened on first use and closed when the Scenario ends.
- Before every Step the core runs `set headers` with the Step's `traceparent` and `baggage`, so every request the page makes carries the Step that caused it. This was checked against agent-browser 0.38: `set headers` takes effect for later requests without a navigation. Origin-scoped `--headers` on `open` only changes on the next `open`, and it takes precedence over `set headers`, so the Adapter does not use it.
- **Known limit:** `set headers` applies to every origin. Cross-origin requests from the page (third-party scripts, a separate API origin) carry `traceparent` and `baggage` too, and those headers are not CORS-safelisted, so such requests get a preflight. An API origin must allow them (`Access-Control-Allow-Headers: traceparent, baggage`). A per-origin allow list is a follow-up.

## Configuration

```toml
[browser]
adapter = "agent-browser"
command = ["agent-browser"]
args = ["--headed"]          # Browser Host and launch flags, e.g. ["--cdp", "9222"], ["--proxy", "http://127.0.0.1:7412"]
```

## Scenario Videos

When `hunt.toml` has a `[server]` and its token is set, `hunt run` records a video of each Scenario that opens a browser, from the first browser call until the Scenario ends. The hosted service is the only place that keeps them ([docs/hosted.md](hosted.md#scenario-videos)): Hunt records to a private temporary directory, sends the videos when the run ends, and deletes the directory. Without a server, and in `hunt explore`, nothing is recorded.

- It needs `ffmpeg` with `libx264` on `PATH`, where agent-browser runs. If it is missing, Hunt says so once and the run goes on. A video that cannot be recorded or sent never fails a run.
- Videos are H.264 MP4 at 15 frames per second. Recording does not change the screenshots.
- A video shows what the page showed, including values that `mask` hides in a Screen's screenshot. Turn it off with `video = false` under `[browser]` if that is not acceptable.

Screenshots go to `artifacts` (default `.hunt/runs`) under the run id and the Scenario.
