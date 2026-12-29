# Browser API and Browser Adapters

Steps use `ctx.browser` (`packages/hunt/src/browser.ts`). Each call becomes a `browser.*` request to the hunt core, and the core's **Browser Adapter** carries it out. There are two:

| `[browser] adapter` | Drives | Needs |
|---|---|---|
| `agent-browser` (default) | Chrome, through [agent-browser](https://github.com/vercel-labs/agent-browser) | `agent-browser` on `PATH` |
| `playwright` | Chromium, Firefox or WebKit, through [Playwright](https://playwright.dev) | `playwright` in the project (`npm install -D playwright && npx playwright install chromium`) and Node.js |

Steps are the same on both. Decisions: [the browser API ADR](adr/2026-12-01-hunt-browser-api-agent-browser-first-adr.md), [the Playwright ADR](adr/2026-12-22-playwright-adapter-adr.md).

| SDK | agent-browser |
|---|---|
| `open(url)` | `open <url>` |
| `click(t)`, `fill(t, v)` | `click <css>` or `find role\|label\|text\|placeholder\|testid <value> click\|fill [--name]` |
| `text(t)`, `url()` | `get text <css>` / `find … text`, `get url` |
| `waitFor({text\|url\|css})` | `wait --text`, `wait --url`, `wait <css>` |
| `press(key)`, `eval(js)`, `snapshot()` | `press`, `eval`, `snapshot` |
| `screenshot({name, full})` | `screenshot <artifacts>/<run>/<scenario>/<name>.png` |
| `vitals()`, `a11y()` | `vitals --json`, `a11y --json` |
| `emulate({ viewport, scale, colorScheme })` | `set viewport`, `set media` |
| `playwright()` | `get cdp-url`, then Playwright connects itself |

Targets: a CSS string, or `{ role, name? }`, `{ label }`, `{ text }`, `{ placeholder }`, `{ testid }`, `{ css }`.

### Differences

- `snapshot()` returns each tool's own accessibility tree text, so a data Snapshot of it is tied to one Adapter. So is a screenshot Baseline: browsers draw differently.
- `vitals()` with agent-browser reloads the page to measure it. Playwright reads what the current page has recorded. LCP, CLS and INP exist only in Chromium.
- `a11y()` with Playwright needs `axe-core` in the project (`npm install -D axe-core`).
- With Playwright an action waits up to 15 s for its element.
- `emulate({ scale })` and `playwright()` need agent-browser.

## Window and color scheme

```ts
await ctx.browser.emulate({ viewport: { width: 390, height: 844 }, scale: 2, colorScheme: "dark" });
```

It holds for the rest of the Scenario, for the open page and later ones. What you leave out stays as it is. It does not pretend a touch screen.

## Reaching the engine

For what the browser API cannot do, a Step takes the [Playwright](https://playwright.dev) `Page` of the tab that the API acts on:

```ts
import type { Page } from "playwright-core";

const page = await ctx.browser.playwright<Page>();
await page.route("**/api/machines", (r) => r.fulfill({ status: 500 }));
await page.frameLocator("iframe").getByRole("button", { name: "Approve" }).click();
```

It is a second connection to the same Chrome, so `ctx.browser`, `ctx.screen` and Scenario Videos show what it does, and its requests carry the Step's trace. Playwright's locators see into open shadow roots, which agent-browser's selectors do not.

- The project brings `playwright-core` (`npm install -D playwright-core`). It downloads no browser.
- The Step Host has to be Node.js.
- Hunt ends the connection after the Scenario's `After` hooks. Do not close the page's context or browser yourself.
- Such Steps work with the agent-browser Adapter only. Decision: [the ADR](adr/2026-12-29-playwright-attaches-adr.md).

## Sessions and trace context

- Every Scenario run gets its own session, an agent-browser session or a Playwright browser context (`hunt-<run>-<trace>`): an isolated browser with its own cookies and tabs. It is opened on first use and closed when the Scenario ends.
- Before every Step the core runs `set headers` with the Step's `traceparent` and `baggage`, so every request the page makes carries the Step that caused it. This was checked against agent-browser 0.38: `set headers` takes effect for later requests without a navigation. Origin-scoped `--headers` on `open` only changes on the next `open`, and it takes precedence over `set headers`, so the Adapter does not use it.
- **Known limit:** `set headers` applies to every origin. Cross-origin requests from the page (third-party scripts, a separate API origin) carry `traceparent` and `baggage` too, and those headers are not CORS-safelisted, so such requests get a preflight. An API origin must allow them (`Access-Control-Allow-Headers: traceparent, baggage`). A per-origin allow list is a follow-up.

## Configuration

```toml
[browser]
adapter = "agent-browser"
command = ["agent-browser"]
args = ["--headed"]          # Browser Host and launch flags, e.g. ["--cdp", "9222"], ["--proxy", "http://127.0.0.1:7412"]
```

```toml
[browser]
adapter = "playwright"
engine = "firefox"           # chromium (default), firefox or webkit
# command = ["node"]         # the Node.js that runs Playwright
# args = ["--headed"]        # also --proxy URL, --channel NAME, --executable-path PATH, --cdp URL;
                             # anything else goes to the browser's command line
```

## Scenario Videos

When `hunt.toml` has a `[server]` and its token is set, `hunt run` records a video of each Scenario that opens a browser, from the first browser call until the Scenario ends. The hosted service is the only place that keeps them ([docs/hosted.md](hosted.md#scenario-videos)): Hunt records to a private temporary directory, sends the videos when the run ends, and deletes the directory. Without a server, and in `hunt explore`, nothing is recorded.

- It needs `ffmpeg` with `libx264` on `PATH`, where the browser runs. With Playwright, also its own recorder (`npx playwright install ffmpeg`). If it is missing, Hunt says so once and the run goes on. A video that cannot be recorded or sent never fails a run.
- Videos are H.264 MP4 at 15 frames per second. Recording does not change the screenshots.
- A video shows what the page showed, including values that `mask` hides in a Screen's screenshot. Turn it off with `video = false` under `[browser]` if that is not acceptable.

Screenshots go to `artifacts` (default `.hunt/runs`) under the run id and the Scenario. When a Step or an `After` hook fails while the browser is open, the page as it was then is kept there as `failed.png`, and the output names the file. No `mask` applies to that picture.
