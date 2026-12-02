import assert from "node:assert/strict";
import { Then, When, type Context, type Row } from "@slopkit/hunt";

const parse = (arg: string): unknown => (arg === "null" ? null : /^\d+$/.test(arg) ? Number(arg) : arg);

When("I query {string} with {string}", async (ctx: Context, sql: string, param: string) => {
  ctx.state.rows = await ctx.db.query(sql, [param]);
});

When("I query {string} with {int} and {string}", async (ctx: Context, sql: string, a: number, b: string) => {
  ctx.state.rows = await ctx.db.query(sql, [a, b]);
});

When("I query {string} with null", async (ctx: Context, sql: string) => {
  ctx.state.rows = await ctx.db.query(sql, [null]);
});

When("I query {string} with no parameters", async (ctx: Context, sql: string) => {
  ctx.state.rows = await ctx.db.query(sql);
});

Then("I get these names: {}", (ctx: Context, names: string) => {
  assert.deepEqual((ctx.state.rows as Row[]).map((r) => r.name), names.split(", "));
});

Then("the count is {int}", (ctx: Context, n: number) => {
  assert.deepEqual((ctx.state.rows as Row[])[0], { n });
});

Then("the rows match the Snapshot", async (ctx: Context) => {
  await ctx.expect(ctx.state.rows).toMatchSnapshot();
});

When("I try to query {string}", async (ctx: Context, sql: string) => {
  try {
    await ctx.db.query(sql);
    ctx.state.refusal = null;
  } catch (e) {
    ctx.state.refusal = (e as Error).message;
  }
});

Then("it is refused with {string}", (ctx: Context, reason: string) => {
  assert.ok(ctx.state.refusal, "the query was not refused");
  assert.ok((ctx.state.refusal as string).includes(reason), `refused, but with: ${ctx.state.refusal}`);
});

Then("the users are unchanged", async (ctx: Context) => {
  const rows = await ctx.db.query<{ n: number; plans: string }>(
    "select count(*)::int as n, string_agg(plan, ',' order by id) as plans from users",
  );
  assert.deepEqual(rows[0], { n: 3, plans: "trial,paid,paid" });
});
