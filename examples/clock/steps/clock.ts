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
  assert.deepEqual(ctx.clock.drivers, ["jetlag", "product"]);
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
