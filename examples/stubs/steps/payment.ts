import { Given, Then, When, type Context } from "@slopkit/hunt";

const CHARGES = "https://api.stripe.com/v1/charges";

interface Charge {
  status?: number;
  body?: any;
}
const charge = (ctx: Context) => ctx.state as Charge;

Given("the payment provider declines cards", async (ctx) => {
  await ctx.stub({
    host: "api.stripe.com",
    method: "POST",
    path: { exact: "/v1/charges" },
    respond: { status: 402, json: { error: { type: "card_error", code: "card_declined" } } },
  });
});

Given("the payment provider accepts cards", async (ctx) => {
  await ctx.stub({
    host: "api.stripe.com",
    method: "POST",
    path: { exact: "/v1/charges" },
    respond: { status: 200, json: { id: "ch_demo", status: "succeeded" } },
  });
});

Given("the payment provider decides by code", async (ctx) => {
  await ctx.stub({
    host: "api.stripe.com",
    method: "POST",
    path: { exact: "/v1/charges" },
    handler: { module: "handlers/charge.ts", env: { limit: 5000 }, mode: "embedded" },
  });
});

async function send(ctx: Context, res: Response) {
  charge(ctx).status = res.status;
  charge(ctx).body = await res.json().catch(() => null);
}

When("I charge a card", async (ctx) => {
  await send(ctx, await ctx.fetch(CHARGES, { method: "POST", body: "amount=1900" }));
});

When("I charge a large amount", async (ctx) => {
  await send(ctx, await ctx.fetch(CHARGES, { method: "POST", body: "amount=7000" }));
});

When("I charge a card without trace context", async (ctx) => {
  await send(ctx, await fetch(CHARGES, { method: "POST", body: "amount=1900" }));
});

function expectStatus(ctx: Context, status: number) {
  const got = charge(ctx).status;
  if (got !== status) throw new Error(`expected ${status}, got ${got}: ${JSON.stringify(charge(ctx).body)}`);
}

Then("the charge is declined", (ctx) => {
  expectStatus(ctx, 402);
  if (charge(ctx).body?.error?.code !== "card_declined") throw new Error("not card_declined");
});

Then("the charge succeeds", (ctx) => expectStatus(ctx, 200));

Then("Decoy refuses the charge", (ctx) => expectStatus(ctx, 502));

Then("the payment provider was called once", async (ctx) => {
  const calls = await ctx.stubCalls({ host: "api.stripe.com", path: "/v1/charges" });
  if (calls.length !== 1) throw new Error(`expected 1 call, got ${calls.length}`);
});
