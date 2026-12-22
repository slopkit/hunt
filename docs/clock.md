# Clock Shifts

A Step moves the time a Controlled Environment sees through `ctx.clock`:

```ts
When("the Trial is over", async (ctx) => {
  await ctx.clock.shift("15d");          // 15 days ahead of real time, still running
});
// also: ctx.clock.shiftTo("2030-01-01T00:00:00Z", { freeze: true })
//       ctx.clock.advance("1h"), ctx.clock.freeze(), ctx.clock.reset()
```

Durations use Jetlag's syntax: `30d`, `-2h`, `1d12h`, `90m`.

Every operation goes to all Clock Drivers at once, because a Clock Shift moves every part of the Environment together. When a Scenario that touched the clock ends, Hunt resets every driver, even if a Step failed.

## Clock Drivers

| Driver | Enabled by | What it shifts |
|---|---|---|
| `jetlag` | `HUNT_JETLAG_URLS` (comma-separated Jetlag API URLs; `JETLAG_URL` also works) | The Target `HUNT_JETLAG_TARGET` (default `child`) at each URL. `child` is the program a `jetlag run --listen` started, so each service started that way gets its own URL. |
| product-provided | `ClockDriver({...})` in a Step file | Whatever the product exposes, for example a "set time" endpoint. |

```ts
import { ClockDriver } from "@slopkit/hunt";

ClockDriver({
  name: "billing",
  shift: async ({ offset, at, freeze }) => { await fetch(`${billing}/test/time`, { method: "PUT", body: JSON.stringify({ offset, at, freeze }) }); },
  advance: async (by) => { /* ... */ },
  freeze: async (at) => { /* ... */ },
  reset: async () => { await fetch(`${billing}/test/time`, { method: "DELETE" }); },
});
```

With no driver configured, `ctx.clock` fails the Step with a message saying how to add one.

## The browser

The pages of the Scenario's own browser move with every Clock Shift, as the driver `browser`. It needs no setup, and it applies to pages that are already open and to those opened later. It does not count as a driver by itself: shifting only the browser would leave the product behind.

What moves is the wall clock: `Date`, and `Intl.DateTimeFormat` when it formats "now". Like Jetlag, Hunt leaves timers, `performance.now()` and animations alone. With agent-browser this happens over the browser's DevTools connection and covers every tab, iframe and worker. With Playwright, a worker gets the clock just after it starts, so code that reads the time in a worker's first moments may still see real time.

The browser itself stays on real time: it expires cookies and cached responses, and checks certificates, by the machine's clock. A cookie with an `Expires` date from a server shifted into the past may be dropped at once; `Max-Age` is not affected.

## Limits

- A Clock Shift holds the whole Environment. The runner is sequential today, so this is safe; parallel workers (H3) must run clock-shifting Scenarios alone.
- Jetlag does not move monotonic clocks, and only the program `jetlag run` started is shifted, not its children.
