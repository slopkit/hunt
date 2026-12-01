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

export const PROTOCOL_VERSION = "0.1";

export type StepKeyword = "Given" | "When" | "Then" | "Step";

/** A Gherkin data table: rows of cells, header row first. */
export type DataTable = string[][];

export interface ScenarioInfo {
  id: string;
  feature: string;
  name: string;
  tags: string[];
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

/** Runs after each Scenario, even when a Step failed. */
export function After(fn: HookFn): void {
  registry.after.push(fn);
}
