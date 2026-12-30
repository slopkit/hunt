/**
 * Step definition SDK for SlopKit Hunt.
 *
 * ```ts
 * import { Given, When, Then } from "@slopkit/hunt";
 *
 * Given("an Account {string}", async (ctx, name: string) => {
 *   ctx.state.account = await signUp(name);
 * });
 * ```
 *
 * Step files run inside a Step Host that `hunt run` starts in the runtime set
 * in `hunt.toml` (Node, Bun or Deno). Terms follow Hunt's CONTEXT.md.
 */

import type { Browser } from "./browser.ts";
import type { StubCall, StubCallFilter, StubRule } from "./stubs.ts";
import type { Clock } from "./clock.ts";
import type { Db } from "./db.ts";
import type { Terminal } from "./terminal.ts";
import type { Expectation, ScreenOptions, ScreenResult } from "./snapshot.ts";

export type { Browser, Emulation, Target } from "./browser.ts";
export type { Db, DataSource, Row } from "./db.ts";
export type { Terminal, TapeRun, TapeCommand, TapeExpectation, TapeOptions } from "./terminal.ts";

export { ClockDriver } from "./clock.ts";
export { Serializer, hideKeys, serialize } from "./snapshot.ts";
export type { Expectation, ScreenOptions, ScreenResult, SerializerDefinition, SnapshotOutcome } from "./snapshot.ts";
export type { Clock, ClockDriverDefinition, Offset } from "./clock.ts";

export type {
  PathMatch,
  StubCall,
  StubCallFilter,
  StubHandler,
  StubRespond,
  StubResponse,
  StubRule,
  StubWithHandler,
} from "./stubs.ts";

export const PROTOCOL_VERSION = "0.1";

export type StepKeyword = "Given" | "When" | "Then" | "Step";

/** A Gherkin data table: rows of cells, header row first. */
export type DataTable = string[][];

export interface ScenarioInfo {
  id: string;
  feature: string;
  name: string;
  tags: string[];
  runId: string;
  traceId: string;
}

/** W3C trace context of the Step that is running. */
export interface StepTrace {
  traceId: string;
  spanId: string;
  traceparent: string;
  /** `hunt.run`, `hunt.scenario` and `hunt.step` entries. */
  baggage: string;
}

/** Per-Scenario context passed as the first argument to every Step. */
export interface Context {
  readonly scenario: ScenarioInfo;
  /** Free-form state shared by the Steps of one Scenario. */
  readonly state: Record<string, unknown>;
  /** Writes a line to the run's output, attributed to the current Step. */
  log(message: string): void;
  /** Calls a Hunt core service (browser, snapshots, stubs...). */
  call<T = unknown>(method: string, params?: unknown): Promise<T>;
  /** Trace context of the running Step. Changes with every Step. */
  readonly trace: StepTrace;
  /** Headers that tie a request to the running Step: `traceparent` and `baggage`. */
  traceHeaders(): Record<string, string>;
  /**
   * `fetch` that adds the running Step's `traceparent` and `baggage`.
   * Existing `baggage` entries in `init.headers` are kept.
   */
  fetch(input: string | URL | Request, init?: RequestInit): Promise<Response>;
  /**
   * Registers a Stub for this Scenario: a Decoy Rule that only answers
   * requests carrying this Scenario run's baggage. Removed when the Scenario
   * ends. Returns the Decoy Rule id. Give `respond` for a fixed answer or `handler`
   * (a module path) for one computed by code.
   */
  stub(rule: StubRule): Promise<string>;
  /** Calls Decoy intercepted for this Scenario run, oldest first. */
  stubCalls(filter?: StubCallFilter): Promise<StubCall[]>;
  /** This Scenario run's browser, opened on first use. */
  readonly browser: Browser;
  /**
   * Clock Shifts across every Clock Driver (Jetlag, product-provided). A
   * Scenario that shifts the clock is reset when it ends.
   */
  readonly clock: Clock;
  /**
   * Read-only SQL against the Data Sources in hunt.toml:
   * `await ctx.db.query("select * from users where id = $1", [id])`.
   */
  readonly db: Db;
  /**
   * Command-line programs: `await ctx.terminal.tape("tapes/download.tape")`
   * plays a VHS Tape in a recorded shell and checks its expectations.
   */
  readonly terminal: Terminal;
  /**
   * Declares that the Scenario reached a Screen (and optional Screen State).
   * With a browser open, its screenshot is compared with the Baseline.
   */
  screen(name: string, state?: string, options?: ScreenOptions): Promise<ScreenResult>;
  /** Jest-style data Snapshots: `await ctx.expect(value).toMatchSnapshot()`. */
  expect(value: unknown): Expectation;
}

/** Adds `traceparent` and merges `baggage` into `headers`. */
export function withTraceHeaders(headers: HeadersInit | undefined, trace: StepTrace): Headers {
  const h = new Headers(headers);
  h.set("traceparent", trace.traceparent);
  const existing = h.get("baggage");
  h.set("baggage", existing ? `${existing},${trace.baggage}` : trace.baggage);
  return h;
}

export type StepFn = (ctx: Context, ...args: any[]) => unknown | Promise<unknown>;
export type HookFn = (ctx: Context) => unknown | Promise<unknown>;

export interface StepDefinition {
  keyword: StepKeyword;
  pattern: string | RegExp;
  fn: StepFn;
  location?: string;
}

export interface Registry {
  steps: StepDefinition[];
  before: HookFn[];
  after: HookFn[];
}

// One registry per process, even if the SDK is loaded twice (for example once
// by the Step Host and once through a symlinked workspace copy).
const KEY = Symbol.for("@slopkit/hunt/registry");
const globalRegistry = globalThis as unknown as Record<symbol, Registry>;
export const registry: Registry = (globalRegistry[KEY] ??= {
  steps: [],
  before: [],
  after: [],
});

function callerLocation(): string | undefined {
  const stack = new Error().stack?.split("\n") ?? [];
  // [0] "Error", [1] callerLocation, [2] define, [3] Given/When/Then, [4] step file
  const line = stack[4]?.trim().replace(/^at\s+/, "");
  const match = line?.match(/\(?([^()\s]+:\d+:\d+)\)?$/);
  return match?.[1]?.replace(/^file:\/\//, "");
}

function define(keyword: StepKeyword, pattern: string | RegExp, fn: StepFn): void {
  registry.steps.push({ keyword, pattern, fn, location: callerLocation() });
}

/** Defines a Given Step. Patterns are Cucumber Expressions or RegExps. */
export function Given(pattern: string | RegExp, fn: StepFn): void {
  define("Given", pattern, fn);
}

/** Defines a When Step. */
export function When(pattern: string | RegExp, fn: StepFn): void {
  define("When", pattern, fn);
}

/** Defines a Then Step. */
export function Then(pattern: string | RegExp, fn: StepFn): void {
  define("Then", pattern, fn);
}

/** Defines a Step usable with any keyword. */
export function Step(pattern: string | RegExp, fn: StepFn): void {
  define("Step", pattern, fn);
}

/** Runs before each Scenario's first Step. */
export function Before(fn: HookFn): void {
  registry.before.push(fn);
}

/** Runs after each Scenario, even when a Step failed. One that throws fails the Scenario. */
export function After(fn: HookFn): void {
  registry.after.push(fn);
}
