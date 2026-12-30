import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { After, Given, Then, When, type Context } from "@slopkit/hunt";
import type { Page } from "playwright-core";

const PAGE = `<!doctype html><title>Parts</title><style>body { background: canvas; color-scheme: light dark }</style>
<x-part></x-part>
<script>
  customElements.define("x-part", class extends HTMLElement {
    connectedCallback() {
      const root = this.attachShadow({ mode: "open" });
      root.innerHTML = "<button>Ask</button> <output>nothing yet</output> <time>" + performance.now() + Math.random() + "</time>";
      root.querySelector("button").onclick = async () => {
        await fetch("/seen");
        root.querySelector("output").textContent = await (await fetch("/answer")).text();
      };
    }
  });
</script>`;

interface State { server: Server; seen: (string | undefined)[]; trace: string }
const state = (ctx: Context) => ctx.state as unknown as State;
const playwright = (ctx: Context) => ctx.browser.playwright<Page>();
const shown = (ctx: Context) => ctx.browser.eval<[number, number, number, boolean]>(
  "[innerWidth, innerHeight, devicePixelRatio, matchMedia('(prefers-color-scheme: dark)').matches]");

Given("a page made of web components", async (ctx) => {
  const s = state(ctx);
  s.seen = [];
  s.server = createServer((req, res) => {
    if (req.url === "/seen") s.seen.push(req.headers.traceparent as string | undefined);
    res.setHeader("content-type", "text/html");
    res.end(PAGE);
  });
  await new Promise<void>((done) => s.server.listen(0, "127.0.0.1", done));
  await ctx.browser.open(`http://127.0.0.1:${(s.server.address() as AddressInfo).port}/`);
});

When("Playwright answers a request of the page and presses a button in a shadow root", async (ctx) => {
  const page = await playwright(ctx);
  assert.equal(await playwright(ctx), page, "one connection for a Scenario");
  await page.route("**/answer", (r) => r.fulfill({ body: "from Playwright" }));
  state(ctx).trace = ctx.trace.traceparent;
  await page.getByRole("button", { name: "Ask" }).click();
  await page.getByText("from Playwright").waitFor();
});

Then("Hunt's browser calls see the result", async (ctx) => {
  const js = "document.querySelector('x-part').shadowRoot.querySelector('output').textContent";
  assert.equal(await ctx.browser.eval(js), "from Playwright");
});

Then("the request carried the trace of the Step that pressed it", (ctx) => {
  assert.deepEqual(state(ctx).seen, [state(ctx).trace]);
});

const PLACES = { "dark phone": [390, 844, 2, true], "light desktop": [1440, 900, 1, false] } as const;
When(/^the page is shown on a (dark phone|light desktop)$/, async (ctx, place: keyof typeof PLACES) => {
  const [width, height, scale, dark] = PLACES[place];
  await ctx.browser.emulate({ viewport: { width, height }, scale, colorScheme: dark ? "dark" : "light" });
});

Then(/^the page and Playwright agree that it is a (dark phone|light desktop)$/, async (ctx, place: keyof typeof PLACES) => {
  assert.deepEqual(await shown(ctx), PLACES[place]);
  const page = await playwright(ctx);
  assert.equal(await page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches), PLACES[place][3]);
  assert.deepEqual(await shown(ctx), PLACES[place], "Playwright changes nothing by being there");
});

Then("the Screen is kept without a Snapshot", async (ctx) => {
  const first = await ctx.screen("Parts", "random", { compare: false });
  const second = await ctx.screen("Parts", "random", { compare: false });
  for (const r of [first, second]) {
    assert.equal(r.outcome, null);
    assert.ok(existsSync(r.screenshot!));
  }
  assert.notEqual(first.screenshot, second.screenshot);
});

Then("a mask hides what is in a shadow root, and gives it back", async (ctx) => {
  const time = () => ctx.browser.eval<string>("document.querySelector('x-part').shadowRoot.querySelector('time').textContent");
  const before = await time();
  const kept = async (mask: string[]) => readFileSync((await ctx.screen("Masked", undefined, { compare: false, mask })).screenshot!);
  const masked = await kept(["time"]);
  assert.equal(await time(), before);
  await ctx.browser.eval("void (document.querySelector('x-part').shadowRoot.querySelector('time').textContent = 'another')");
  assert.deepEqual(await kept(["time"]), masked, "what is hidden changes no pixel");
});

Then("a mask gives an element back with everything inside it", async (ctx) => {
  await ctx.browser.eval(`void document.body.insertAdjacentHTML("beforeend",
    "<button id=save><svg width=8 height=8></svg> <b>Save</b></button>")`);
  await ctx.browser.eval("void (document.querySelector('#save b').onclick = () => { document.title = 'saved'; })");
  const html = () => ctx.browser.eval<string>("document.querySelector('#save').innerHTML");
  const before = await html();
  // The second selector matches inside what the first one hides.
  await ctx.screen("Masked button", undefined, { compare: false, mask: ["#save", "#save b"] });
  assert.equal(await html(), before);
  assert.equal(await ctx.browser.eval("document.querySelector('#save b').click(), document.title"), "saved");
});

After((ctx) => {
  state(ctx).server?.close();
  if (ctx.scenario.tags.some((t) => t.replace("@", "") === "broken")) assert.fail("the hook found something");
});
