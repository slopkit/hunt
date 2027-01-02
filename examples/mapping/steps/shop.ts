import { readFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { After, Given, Then, When, type Context } from "@slopkit/hunt";

const shop = (ctx: Context) => ctx.state as { server?: Server };
const TYPES: Record<string, string> = { html: "text/html", js: "text/javascript", css: "text/css", svg: "image/svg+xml" };

/** Stands in for a Sensor of Stalker: says that `greeting` ran for the request that had this baggage. */
async function report(baggage: string): Promise<void> {
  const { STALKER_ENDPOINT, STALKER_COVERAGE_KEYS = "" } = process.env;
  if (!STALKER_ENDPOINT) return;
  const entries = new Map(baggage.split(",").map((entry) => entry.split("=") as [string, string]).map(([k, v]) => [k, decodeURIComponent(v)]));
  const requestKey = STALKER_COVERAGE_KEYS.split(",").map((key) => `${key}=${entries.get(key)}`).join(",");
  const functions = [{ name: "greeting", line: 3, column: 1, endLine: 5, endColumn: 2, count: 1 }];
  await fetch(`${STALKER_ENDPOINT}/v1/coverage`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ coverage: [{ service: "shop", requestKey, file: join(import.meta.dirname, "../server/greeting.ts"), granularity: "function", functions }] }),
  });
}

Given("the shop is open", async (ctx) => {
  const server = createServer(async (request, response) => {
    const path = request.url!.replace(/^\/v-\d+/, "");
    if (path === "/greeting") {
      await report(String(request.headers.baggage));
      response.end("Hello from the server");
      return;
    }
    const file = await readFile(join(import.meta.dirname, "..", path)).catch(() => undefined);
    response.writeHead(file ? 200 : 404, { "content-type": TYPES[path.split(".").at(-1)!] ?? "text/plain" }).end(file);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  shop(ctx).server = server;
  await ctx.browser.open(`http://127.0.0.1:${(server.address() as AddressInfo).port}/site/index.html`);
});

When("I press {string}", async (ctx, name: string) => {
  await ctx.browser.click({ role: "button", name });
});

Then("I see {string}", async (ctx, text: string) => {
  await ctx.browser.waitFor({ text });
});

After(async (ctx) => {
  const { server } = shop(ctx);
  server?.closeAllConnections();
  server?.close();
});
