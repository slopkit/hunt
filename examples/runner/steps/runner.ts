import assert from "node:assert/strict";
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Given, Then, When, type Context } from "@slopkit/hunt";

// Each running Scenario leaves a marker file here, so Scenarios can see which
// others run at the same time (across Step Host processes).
const active = process.env.RUNNER_ACTIVE_DIR ?? join(tmpdir(), "hunt-runner-active");
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

When("I work for {int} ms", async (ctx: Context, ms: number) => {
  mkdirSync(active, { recursive: true });
  const mine = join(active, `${process.pid}-${ctx.scenario.id.replace(/\W/g, "_")}`);
  writeFileSync(mine, "");
  ctx.state.mine = mine;
  await sleep(ms);
  ctx.state.seen = readdirSync(active).length;
  ctx.log(`running at once: ${ctx.state.seen}`);
  rmSync(mine, { force: true });
});

Then("I saw at most the other workers", (ctx: Context) => {
  assert.ok((ctx.state.seen as number) >= 1);
});

Then("I was the only Scenario running", (ctx: Context) => {
  assert.equal(ctx.state.seen, 1, `${ctx.state.seen} Scenarios ran at once`);
});

const basket = (ctx: Context) => (ctx.state.basket ??= { total: 0, notes: [] as string[] }) as {
  total: number;
  notes: string[];
};

Given("a basket", (ctx: Context) => {
  ctx.state.basket = { total: 0, notes: [] };
});

Given("the basket is empty", (ctx: Context) => {
  assert.equal(basket(ctx).total, 0);
});

When("I add the items:", (ctx: Context, table: string[][]) => {
  for (const [, price] of table.slice(1)) basket(ctx).total += Number(price);
});

When("I note:", (ctx: Context, text: string) => {
  basket(ctx).notes.push(text);
});

When(/^I add "([^"]+)" at (\d+)$/, (ctx: Context, _item: string, price: string) => {
  basket(ctx).total += Number(price);
});

Then("the basket costs {int}", (ctx: Context, total: number) => {
  assert.equal(basket(ctx).total, total);
});

Then("the basket has nothing", (ctx: Context) => assert.equal(basket(ctx).total, 0));

When("I do something ambiguous", () => {});
Given("I do something {word}", () => {});
