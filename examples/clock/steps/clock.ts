import assert from "node:assert/strict";
import { ClockDriver, Step, Then, When } from "@slopkit/hunt";

const DAY = 86_400_000;
const server = process.env.CLOCK_SERVER_URL ?? "http://127.0.0.1:17430";

// A product-provided Clock Driver: here it only records calls.
const asked: string[] = [];
ClockDriver({
  name: "product",
  async shift({ offset, at }) {
    asked.push(`shift ${offset ?? at}`);
  },
  async advance(by) {
    asked.push(`advance ${by}`);
  },
  async freeze() {
    asked.push("freeze");
  },
  async reset() {
    asked.push("reset");
  },
});

async function serverAhead(): Promise<number> {
  const res = await fetch(server);
  const { now } = (await res.json()) as { now: number };
  return now - Date.now();
}

function expectAhead(actual: number, days: number) {
  assert.ok(Math.abs(actual - days * DAY) < 60_000, `server is ${actual / DAY} days ahead, want ${days}`);
}

Step("the server's clock is real time", async () => expectAhead(await serverAhead(), 0));

When("the clock is shifted {word}", async (ctx, offset: string) => {
  assert.deepEqual(ctx.clock.drivers, ["jetlag", "product", "browser"]);
  await ctx.clock.shift(offset);
});

When("the clock advances {word}", async (ctx, by: string) => ctx.clock.advance(by));

Then("the server's clock is {int} days ahead", async (_ctx, days: number) =>
  expectAhead(await serverAhead(), days),
);

Then("the product Clock Driver was asked to shift {string}", async (_ctx, offset: string) => {
  assert.ok(asked.includes(`shift ${offset}`), asked.join(", "));
});

Then("the product Clock Driver was reset", async () => {
  assert.equal(asked.at(-1), "reset", asked.join(", "));
});

// The browser moves with the product: the page's own clock, a page opened
// after the Clock Shift, and what a page's frames and workers see.
const NOW = `(async () => {
  const worker = new Worker(URL.createObjectURL(new Blob(["onmessage = () => postMessage(Date.now())"])));
  const frame = document.createElement("iframe");
  frame.srcdoc = "<p>frame</p>";
  await new Promise((r) => { frame.onload = r; document.body.append(frame); });
  // Playwright gives a new worker the clock just after it starts.
  await new Promise((r) => setTimeout(r, 200));
  return {
    now: Date.now(),
    made: new Date().getTime(),
    called: Date.parse(Date()),
    text: Date.parse(new Intl.DateTimeFormat("en-US", { dateStyle: "short", timeStyle: "long", timeZone: "UTC" }).format()),
    frame: frame.contentWindow.Date.now(),
    worker: await new Promise((r) => { worker.onmessage = (e) => r(e.data); worker.postMessage(0); }),
    same: new Date() instanceof Date && new Date(5).getTime() === 5,
  };
})()`;

Step("a page is open", async (ctx) => ctx.browser.open(server));
When("the page is reloaded", async (ctx) => ctx.browser.open(server));

Then("the browser's clock is {int} days ahead", async (ctx, days: number) => {
  const { same, ...clocks } = await ctx.browser.eval<Record<string, number | boolean>>(NOW);
  assert.ok(same);
  for (const [what, now] of Object.entries(clocks)) {
    const ahead = (now as number) - Date.now();
    assert.ok(Math.abs(ahead - days * DAY) < 60_000, `${what} is ${ahead / DAY} days ahead, want ${days}`);
  }
});

When("the clock freezes at {string}", async (ctx, at: string) => ctx.clock.shiftTo(at, { freeze: true }));

Then("the page shows {string} twice", async (ctx, at: string) => {
  for (let i = 0; i < 2; i++) {
    assert.equal(await ctx.browser.eval("new Date().toISOString()"), at);
    await new Promise((r) => setTimeout(r, 20));
  }
});
