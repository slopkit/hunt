import { Given, Serializer, Then, hideKeys } from "@slopkit/hunt";

// Ids and timestamps change every run: keep them out of the Snapshot.
Serializer(hideKeys(["id", "created_at"]));

Given("an Account {string} signs up", (ctx, name: string) => {
  ctx.state.account = {
    id: crypto.randomUUID(),
    created_at: new Date().toISOString(),
    name,
    // SNAPSHOT_PLAN lets scripts/test-snapshots.sh change the value.
    plan: process.env.SNAPSHOT_PLAN ?? "trial",
    limits: { seats: 3, projects: 10 },
  };
});

Then("the Account matches its Snapshot", (ctx) => ctx.expect(ctx.state.account).toMatchSnapshot());

Then("the Account's plan matches the Snapshot {string}", (ctx, name: string) =>
  ctx.expect((ctx.state.account as { plan: string }).plan).toMatchSnapshot(name),
);

Then("the Scenario reached the {string} Screen in state {string}", (ctx, screen: string, state: string) =>
  ctx.screen(screen, state),
);

// Inline: Hunt writes the Snapshot into this call the first time (and with -u).
// `await` it: Bun loses track of where a returned (tail) call came from.
Then("the Account's plan and limits match the inline Snapshot", async (ctx) => {
  const { plan, limits } = ctx.state.account as { plan: string; limits: object };
  await ctx.expect({ plan, limits }).toMatchInlineSnapshot();
});
