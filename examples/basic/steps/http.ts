import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { After, Given, Then, When, type Context, type StepTrace } from "@slopkit/hunt";

interface Echo {
  server?: Server;
  url?: string;
  seen?: Record<string, string | string[] | undefined>;
  sentWith?: StepTrace;
}

const echo = (ctx: Context) => ctx.state as Echo;

Given("an echo server", async (ctx) => {
  const server = createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify(req.headers));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  echo(ctx).server = server;
  echo(ctx).url = `http://127.0.0.1:${port}/`;
});

When("I call the echo server with baggage {string}", async (ctx, baggage: string) => {
  const res = await ctx.fetch(echo(ctx).url!, { headers: { baggage } });
  echo(ctx).seen = await res.json();
  echo(ctx).sentWith = { ...ctx.trace };
});

Then("the echo server saw this Scenario's trace context", (ctx) => {
  const { seen, sentWith } = echo(ctx);
  if (seen?.traceparent !== sentWith?.traceparent) {
    throw new Error(`traceparent ${seen?.traceparent} != ${sentWith?.traceparent}`);
  }
  if (!String(seen?.traceparent).includes(ctx.scenario.traceId)) {
    throw new Error("traceparent is not in this Scenario's trace");
  }
  const baggage = String(seen?.baggage);
  for (const key of ["hunt.run=", "hunt.scenario=", "hunt.step=1"]) {
    if (!baggage.includes(key)) throw new Error(`baggage ${baggage} lacks ${key}`);
  }
});

Then("the echo server saw the baggage entry {string}", (ctx, entry: string) => {
  const baggage = String(echo(ctx).seen?.baggage);
  if (!baggage.split(",").includes(entry)) throw new Error(`baggage ${baggage} lacks ${entry}`);
});

After((ctx) => {
  echo(ctx).server?.close();
});
