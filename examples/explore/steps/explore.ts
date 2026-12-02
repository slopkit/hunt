import assert from "node:assert/strict";
import { Before, Given, Then, When, type Context } from "@slopkit/hunt";

Before((ctx) => {
  if (ctx.scenario.tags.includes("exploration")) ctx.log("exploring");
});

// What a Step returns is shown in an Exploration, so an agent can look around.
Given("an Account {string}", (ctx: Context, name: string) => {
  ctx.state.account = { id: 1, name };
  return ctx.state.account;
});

When("I add {int} and {int}", (ctx: Context, a: number, b: number) => {
  ctx.state.sum = a + b;
  return ctx.state.sum;
});

Then("the sum is {int}", (ctx: Context, sum: number) => {
  assert.equal(ctx.state.sum, sum);
});

When("I list the items:", (_ctx: Context, table: string[][]) => table.slice(1).map(([item]) => item));

When("I read the note:", (_ctx: Context, note: string) => note.toUpperCase());

When("I snapshot the Account", async (ctx: Context) => {
  await ctx.expect(ctx.state.account).toMatchSnapshot();
  await ctx.expect(ctx.state.account).toMatchInlineSnapshot();
});

When("I explode", () => {
  throw new Error("boom");
});

When("I read the heading of {string}", async (ctx: Context, html: string) => {
  await ctx.browser.open(`data:text/html,${encodeURIComponent(html)}`);
  return ctx.browser.text({ css: "h1" });
});
