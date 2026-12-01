import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { existsSync } from "node:fs";
import { After, Given, Then, When, type Context } from "@slopkit/hunt";

const PAGE = `<!doctype html>
<html><head><title>Sign up</title></head>
<body data-screen="sign-up">
  <h1>Sign up</h1>
  <form id="f">
    <label for="name">Name</label>
    <input id="name" name="name">
    <button type="submit">Sign up</button>
  </form>
  <p id="out" role="status"></p>
  <script>
    document.getElementById("f").addEventListener("submit", async (e) => {
      e.preventDefault();
      const name = document.getElementById("name").value;
      const r = await fetch("/api/signup", { method: "POST", body: JSON.stringify({ name }) });
      const j = await r.json();
      document.getElementById("out").textContent = "Welcome, " + j.name;
    });
  </script>
</body></html>`;

interface App {
  server?: Server;
  url?: string;
  requests: { method: string; path: string; traceparent?: string; baggage?: string }[];
  clickTrace?: string;
}
const app = (ctx: Context) => ctx.state as unknown as App;

Given("the sign-up page is open", async (ctx) => {
  app(ctx).requests = [];
  const server = createServer((req, res) => {
    app(ctx).requests.push({
      method: req.method!,
      path: req.url!,
      traceparent: req.headers.traceparent as string | undefined,
      baggage: req.headers.baggage as string | undefined,
    });
    if (req.url === "/api/signup") {
      let body = "";
      req.on("data", (c) => (body += c));
      req.on("end", () => {
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify({ name: JSON.parse(body).name }));
      });
      return;
    }
    res.setHeader("content-type", "text/html");
    res.end(PAGE);
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  app(ctx).server = server;
  app(ctx).url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
  await ctx.browser.open(app(ctx).url!);
});

When("I sign up as {string}", async (ctx, name: string) => {
  app(ctx).clickTrace = ctx.trace.traceparent;
  await ctx.browser.fill({ label: "Name" }, name);
  await ctx.browser.click({ role: "button", name: "Sign up" });
});

Then("I see {string}", async (ctx, text: string) => {
  await ctx.browser.waitFor({ text });
  const shown = await ctx.browser.text("#out");
  if (shown !== text) throw new Error(`expected "${text}", saw "${shown}"`);
});

Then("the sign-up request carried the trace of the Step that clicked", (ctx) => {
  const req = app(ctx).requests.find((r) => r.path === "/api/signup");
  if (!req) throw new Error("no sign-up request reached the server");
  if (req.traceparent !== app(ctx).clickTrace) {
    throw new Error(`traceparent ${req.traceparent} != ${app(ctx).clickTrace}`);
  }
  if (!req.baggage?.includes(`hunt.trace=${ctx.scenario.traceId}`)) {
    throw new Error(`baggage ${req.baggage} lacks this Scenario's hunt.trace`);
  }
});

Then("I take a screenshot", async (ctx) => {
  const path = await ctx.browser.screenshot({ name: "welcome" });
  if (!existsSync(path)) throw new Error(`no screenshot at ${path}`);
  ctx.log(`screenshot: ${path}`);
});

After((ctx) => {
  app(ctx).server?.close();
});
