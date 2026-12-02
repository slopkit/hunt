/**
 * Clock Shifts: moving the wall-clock time a Controlled Environment sees.
 *
 * Each Clock Driver applies a Clock Shift to one part of the Environment.
 * `ctx.clock` sends every operation to all configured drivers, so servers,
 * databases and browsers move together. A Scenario that shifted the clock is
 * reset when it ends, even when a Step failed.
 *
 * Built-in driver:
 * - `jetlag`: every Jetlag API in `HUNT_JETLAG_URLS` (comma-separated, or
 *   `JETLAG_URL`), Target `HUNT_JETLAG_TARGET` (default `child`, the program
 *   a `jetlag run --listen` started).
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

/** The drivers a Clock Shift goes to: Jetlag when configured, then custom ones. */
export function clockDrivers(env: Record<string, string | undefined> = process.env) {
  const drivers: ClockDriverDefinition[] = [];
  const urls = jetlagUrls(env);
  if (urls.length) drivers.push(jetlagDriver(urls, env.HUNT_JETLAG_TARGET ?? "child"));
  drivers.push(...custom);
  return drivers;
}

/** `ctx.clock` for one Scenario. `onShift` is called before the first change. */
export function makeClock(onShift: () => void): Clock {
  async function all(op: (d: ClockDriverDefinition) => Promise<void>) {
    const drivers = clockDrivers();
    if (drivers.length === 0) {
      throw new Error(
        "no Clock Driver: set HUNT_JETLAG_URLS (Jetlag) or register one with ClockDriver(...)",
      );
    }
    onShift();
    await Promise.all(drivers.map(op));
  }
  const iso = (t: string | Date) => (t instanceof Date ? t.toISOString() : t);
  return {
    shift: (offset, o) => all((d) => d.shift({ offset, freeze: o?.freeze })),
    shiftTo: (at, o) => all((d) => d.shift({ at: iso(at), freeze: o?.freeze })),
    advance: (by) => all((d) => d.advance(by)),
    freeze: (at) => all((d) => d.freeze(at === undefined ? undefined : iso(at))),
    reset: () => all((d) => d.reset()),
    get drivers() {
      return clockDrivers().map((d) => d.name);
    },
  };
}

/** Resets every driver; used when a Scenario that shifted the clock ends. */
export async function resetClock(): Promise<void> {
  await Promise.all(clockDrivers().map((d) => d.reset()));
}
