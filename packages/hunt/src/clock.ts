/**
 * Clock Shifts: moving the wall-clock time a Controlled Environment sees.
 *
 * Each Clock Driver applies a Clock Shift to one part of the Environment.
 * `ctx.clock` sends every operation to all configured drivers, so servers,
 * databases and browsers move together. A Scenario that shifted the clock is
 * reset when it ends, even when a Step failed.
 *
 * Built-in drivers:
 * - `jetlag`: every Jetlag API in `HUNT_JETLAG_URLS` (comma-separated, or
 *   `JETLAG_URL`), Target `HUNT_JETLAG_TARGET` (default `child`, the program
 *   a `jetlag run --listen` started).
 * - `browser`: the pages of the Scenario's own browser. It joins every Clock
 *   Shift, but does not count as a driver on its own: moving only the browser
 *   would leave the product behind.
 *
 * A product can add its own with `ClockDriver(...)` in a Step file, for
 * example one that calls the product's "set time" endpoint.
 */

/** A Jetlag-style duration: `30d`, `-2h`, `1d12h`, `90m`, `15s`. */
export type Offset = string;

export interface ClockDriverDefinition {
  name: string;
  /** Moves the clock to `offset` ahead of real time, or to the instant `at`. */
  shift(change: { offset?: Offset; at?: string; freeze?: boolean }): Promise<void>;
  /** Moves the clock by `by` from where it is now. */
  advance(by: Offset): Promise<void>;
  /** Stops the clock now, or at `at`. */
  freeze(at?: string): Promise<void>;
  /** Back to real time. */
  reset(): Promise<void>;
}

export interface Clock {
  /** Moves every part of the Environment `offset` ahead of real time (`"15d"`). */
  shift(offset: Offset, options?: { freeze?: boolean }): Promise<void>;
  /** Moves every part of the Environment to the instant `at` (RFC 3339). */
  shiftTo(at: string | Date, options?: { freeze?: boolean }): Promise<void>;
  advance(by: Offset): Promise<void>;
  freeze(at?: string | Date): Promise<void>;
  reset(): Promise<void>;
  /** Names of the drivers a Clock Shift goes to. */
  readonly drivers: string[];
}

const KEY = Symbol.for("@slopkit/hunt/clock-drivers");
const globalDrivers = globalThis as unknown as Record<symbol, ClockDriverDefinition[]>;
const custom: ClockDriverDefinition[] = (globalDrivers[KEY] ??= []);

/** Adds a product-provided Clock Driver. Call it from a Step file. */
export function ClockDriver(driver: ClockDriverDefinition): void {
  custom.push(driver);
}

export function jetlagUrls(env: Record<string, string | undefined> = process.env): string[] {
  const raw = env.HUNT_JETLAG_URLS ?? env.JETLAG_URL ?? "";
  return raw
    .split(",")
    .map((u) => u.trim().replace(/\/$/, ""))
    .filter(Boolean);
}

export function jetlagDriver(urls: string[], target: string): ClockDriverDefinition {
  async function post(path: string, body: Record<string, unknown>) {
    await Promise.all(
      urls.map(async (url) => {
        let res: Response;
        try {
          res = await fetch(`${url}/v1/${path}`, {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({ target, ...body }),
          });
        } catch (e) {
          throw new Error(`cannot reach Jetlag at ${url}: ${(e as Error).message}`);
        }
        const data: any = await res.json().catch(() => null);
        if (!res.ok || data?.ok === false) {
          const why = data?.error?.message ?? JSON.stringify(data?.processes ?? data);
          throw new Error(`Jetlag ${path} at ${url} → ${res.status}: ${why}`);
        }
      }),
    );
  }
  return {
    name: "jetlag",
    shift: ({ offset, at, freeze }) => post("shift", { offset, at, freeze }),
    advance: (by) => post("advance", { by }),
    freeze: (at) => post("freeze", at ? { at } : {}),
    reset: () => post("reset", {}),
  };
}

const UNITS: Record<string, number> = {
  ns: 1e-6,
  us: 1e-3,
  µs: 1e-3,
  ms: 1,
  s: 1000,
  m: 60_000,
  h: 3_600_000,
  d: 86_400_000,
  w: 604_800_000,
};

/** Milliseconds in a Jetlag duration (`"1d12h"`, `"-2h"`). */
export function offsetMs(offset: Offset): number {
  const [, sign, rest] = /^\s*([+-]?)(.*?)\s*$/s.exec(offset)!;
  if (rest === "0") return 0;
  let total = 0;
  const left = rest.replace(/(\d+\.?\d*|\.\d+)(ns|us|µs|ms|s|m|h|d|w)/g, (_, n, unit) => {
    total += Number(n) * UNITS[unit];
    return "";
  });
  if (rest === "" || left !== "") {
    throw new Error(`invalid duration ${JSON.stringify(offset)}: write it like 30d, -2h or 1d12h`);
  }
  return sign === "-" ? -total : total;
}

function instantMs(at: string): number {
  const ms = Date.parse(at);
  if (Number.isNaN(ms)) throw new Error(`invalid time ${JSON.stringify(at)}: write it like 2030-01-01T00:00:00Z`);
  return ms;
}

/** Where a page's clock stands: ahead of real time, or stopped at an instant. */
export interface PageClock {
  offsetMs: number;
  frozenMs: number | null;
}

/** The pages of one Scenario's browser. `apply` moves them. */
export function browserDriver(apply: (clock: PageClock) => Promise<void>): ClockDriverDefinition {
  let clock: PageClock = { offsetMs: 0, frozenMs: null };
  const shown = () => clock.frozenMs ?? Date.now() + clock.offsetMs;
  const set = (next: PageClock) => apply((clock = next));
  return {
    name: "browser",
    async shift({ offset, at, freeze }) {
      const by = at === undefined ? offsetMs(offset ?? "0") : instantMs(at) - Date.now();
      await set({ offsetMs: by, frozenMs: freeze ? Date.now() + by : null });
    },
    async advance(by) {
      const ms = offsetMs(by);
      await set(
        clock.frozenMs === null
          ? { offsetMs: clock.offsetMs + ms, frozenMs: null }
          : { ...clock, frozenMs: clock.frozenMs + ms },
      );
    },
    async freeze(at) {
      await set({ ...clock, frozenMs: at === undefined ? shown() : instantMs(at) });
    },
    async reset() {
      await set({ offsetMs: 0, frozenMs: null });
    },
  };
}

/** The product's drivers: Jetlag when configured, then custom ones. */
export function clockDrivers(env: Record<string, string | undefined> = process.env) {
  const drivers: ClockDriverDefinition[] = [];
  const urls = jetlagUrls(env);
  if (urls.length) drivers.push(jetlagDriver(urls, env.HUNT_JETLAG_TARGET ?? "child"));
  drivers.push(...custom);
  return drivers;
}

/**
 * `ctx.clock` for one Scenario. `onShift` is called before the first change;
 * `browser` moves the Scenario's own pages along with the product.
 */
export function makeClock(onShift: () => void, browser: ClockDriverDefinition): Clock {
  async function all(op: (d: ClockDriverDefinition) => Promise<void>) {
    const drivers = clockDrivers();
    if (drivers.length === 0) {
      throw new Error(
        "no Clock Driver: set HUNT_JETLAG_URLS (Jetlag) or register one with ClockDriver(...)",
      );
    }
    onShift();
    await Promise.all([...drivers, browser].map(op));
  }
  const iso = (t: string | Date) => (t instanceof Date ? t.toISOString() : t);
  return {
    shift: (offset, o) => all((d) => d.shift({ offset, freeze: o?.freeze })),
    shiftTo: (at, o) => all((d) => d.shift({ at: iso(at), freeze: o?.freeze })),
    advance: (by) => all((d) => d.advance(by)),
    freeze: (at) => all((d) => d.freeze(at === undefined ? undefined : iso(at))),
    reset: () => all((d) => d.reset()),
    get drivers() {
      const drivers = clockDrivers();
      return drivers.length ? [...drivers, browser].map((d) => d.name) : [];
    },
  };
}

/** Resets every driver; used when a Scenario that shifted the clock ends. */
export async function resetClock(): Promise<void> {
  await Promise.all(clockDrivers().map((d) => d.reset()));
}
