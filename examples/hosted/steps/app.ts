import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { After, Given, Then, When, type Context } from "@slopkit/hunt";

// HOSTED_ACCENT lets scripts/test-hosted.sh change how the pages look, so a
// second run has screenshots that differ from the Baseline.
const accent = () => process.env.HOSTED_ACCENT ?? "#2255cc";

const page = (screen: string, body: string) => `<!doctype html>
<html><head><title>${screen}</title>
<style>body{font:18px sans-serif;margin:40px;color:#222}h1{color:${accent()}}</style></head>
<body data-screen="${screen}">${body}</body></html>`;

const PAGES: Record<string, string> = {
  "/": page(
    "sign-up",
    `<h1>Sign up</h1>
  <form id="f"><label for="name">Name</label> <input id="name" name="name"> <button type="submit">Sign up</button></form>
  <script>
    document.getElementById("f").addEventListener("submit", (e) => {
      e.preventDefault();
      const name = document.getElementById("name").value;
      document.body.dataset.screen = "welcome";
      document.body.innerHTML = "<h1>Welcome, " + name + "</h1><p id=out>Your trial has started.</p>";
    });
  </script>`,
  ),
  "/pricing": page("pricing", `<h1>Pricing</h1><p>Trial: free. Pro: 12 per seat.</p>`),
};

const app = (ctx: Context) => ctx.state as { server?: Server; url?: string };

Given("the app is open", (ctx) => open(ctx, "/"));
Given("the app is open at {string}", (ctx, path: string) => open(ctx, path));

async function open(ctx: Context, path: string) {
  const server = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    res.end(PAGES[req.url ?? "/"] ?? PAGES["/"]);
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  app(ctx).server = server;
  app(ctx).url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  await ctx.browser.open(app(ctx).url + path);
}

When("I sign up as {string}", async (ctx, name: string) => {
  await ctx.browser.fill({ label: "Name" }, name);
  await ctx.browser.click({ role: "button", name: "Sign up" });
});

Then("they see the {string} Screen", async (ctx, screen: string) => {
  await ctx.browser.waitFor({ css: `body[data-screen="${screen}"]` });
  await ctx.screen(screen);
});

Then("they see the {string} Screen in state {string}", async (ctx, screen: string, state: string) => {
  await ctx.browser.waitFor({ css: `body[data-screen="${screen}"]` });
  await ctx.screen(screen, state);
});

After((ctx) => {
  app(ctx).server?.close();
});
