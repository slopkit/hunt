/**
 * The Step Host: started by `hunt run` in the product's chosen runtime. It
 * loads Step definition files and runs Steps on request. Protocol: JSON-RPC
 * 2.0, one message per line on stdin/stdout (see docs/step-host-protocol.md).
 *
 * stdout belongs to the protocol, so console output is sent to stderr.
 */

import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import {
  CucumberExpression,
  ParameterTypeRegistry,
  RegularExpression,
} from "@cucumber/cucumber-expressions";
import {
  PROTOCOL_VERSION,
  registry,
  withTraceHeaders,
  type Context,
  type ScenarioInfo,
  type StepDefinition,
  type StepTrace,
} from "./index.ts";
import { addStub, removeStubs, stubCalls } from "./stubs.ts";
import { browserDriver, makeClock, resetClock } from "./clock.ts";
import { makeExpect, makeScreen } from "./snapshot.ts";
import { makeBrowser } from "./browser.ts";
import { Engine } from "./engine.ts";
import { makeTerminal } from "./terminal.ts";
import { makeDb } from "./db.ts";

// Keep stdout clean for the protocol.
for (const name of ["log", "info", "debug"] as const) {
  console[name] = (...args: unknown[]) => console.error(...args);
}

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

interface Message {
  jsonrpc: "2.0";
  id?: number | string | null;
  method?: string;
  params?: any;
  result?: Json;
  error?: { code: number; message: string; data?: Json };
}

function send(msg: Message): void {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

// Requests this host sends to the core, waiting for responses.
let nextId = 1;
const pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();

function callCore<T>(method: string, params?: unknown): Promise<T> {
  const id = nextId++;
  return new Promise<T>((resolve, reject) => {
    pending.set(id, { resolve, reject });
    send({ jsonrpc: "2.0", id, method, params: (params ?? null) as Json });
  });
}

function notifyCore(method: string, params: Json): void {
  send({ jsonrpc: "2.0", method, params });
}

// Compiled Step definitions.
const parameterTypes = new ParameterTypeRegistry();
interface Compiled {
  def: StepDefinition;
  expression: CucumberExpression | RegularExpression;
}
let compiled: Compiled[] = [];

function runtimeName(): string {
  const g = globalThis as any;
  if (g.Bun) return `bun ${g.Bun.version}`;
  if (g.Deno) return `deno ${g.Deno.version.deno}`;
  return `node ${process.versions.node}`;
}

function describe(def: StepDefinition): string {
  return def.pattern instanceof RegExp ? def.pattern.toString() : def.pattern;
}

async function initialize(params: { protocolVersion: string; stepFiles: string[] }) {
  const [major] = String(params.protocolVersion).split(".");
  if (major !== PROTOCOL_VERSION.split(".")[0]) {
    throw new Error(
      `hunt core speaks protocol ${params.protocolVersion}, this Step Host speaks ${PROTOCOL_VERSION}`,
    );
  }
  for (const file of params.stepFiles) {
    await import(pathToFileURL(file).href);
  }
  compiled = registry.steps.map((def) => ({
    def,
    expression:
      def.pattern instanceof RegExp
        ? new RegularExpression(def.pattern, parameterTypes)
        : new CucumberExpression(def.pattern, parameterTypes),
  }));
  return {
    protocolVersion: PROTOCOL_VERSION,
    runtime: runtimeName(),
    definitions: registry.steps.map((d) => ({
      keyword: d.keyword,
      pattern: describe(d),
      location: d.location ?? null,
      regex: d.pattern instanceof RegExp,
      lines: linesOf(d),
    })),
  };
}

/** How many lines a definition has, for Mapping Runs. A function with a name is written somewhere else. */
function linesOf({ fn }: StepDefinition): number {
  return fn.name ? 1 : String(fn).split("\n").length;
}

// Scenario contexts by id, with the trace of the Step running in each.
interface Live {
  ctx: Context;
  trace: StepTrace;
  /** Whether this Scenario registered Stubs that must be removed at the end. */
  stubbed: boolean;
  clockShifted: boolean;
  engine: Engine;
}
const contexts = new Map<string, Live>();

function makeContext(info: ScenarioInfo): Live {
  const call = <T>(method: string, params?: unknown) =>
    callCore<T>(method, { scenarioId: info.id, ...(params as object) });
  const live = {
    engine: new Engine(call),
    stubbed: false,
    clockShifted: false,
    trace: {
      traceId: info.traceId,
      spanId: "0000000000000000",
      traceparent: `00-${info.traceId}-0000000000000000-01`,
      baggage: "",
    } as StepTrace,
  } as Live;
  live.ctx = {
    scenario: info,
    state: {},
    get trace() {
      return live.trace;
    },
    traceHeaders() {
      return { traceparent: live.trace.traceparent, baggage: live.trace.baggage };
    },
    fetch(input, init) {
      const headers = withTraceHeaders(
        init?.headers ?? (input instanceof Request ? input.headers : undefined),
        live.trace,
      );
      return fetch(input, { ...init, headers });
    },
    log(message: string) {
      notifyCore("log", { scenarioId: info.id, message });
    },
    call<T>(method: string, params?: unknown) {
      return callCore<T>(method, { scenarioId: info.id, ...(params as object) });
    },
    browser: makeBrowser(call, live.engine),
    terminal: makeTerminal((method, params) =>
      callCore(method, { scenarioId: info.id, ...(params as object) }),
    ),
    db: makeDb((method, params) =>
      callCore(method, { scenarioId: info.id, ...(params as object) }),
    ),
    async stub(rule) {
      live.stubbed = true;
      return addStub(rule, info.runId, info.traceId);
    },
    stubCalls(filter = {}) {
      return stubCalls(filter, info.traceId);
    },
    screen: makeScreen((method, params) =>
      callCore(method, { scenarioId: info.id, ...(params as object) }),
    ),
    expect: makeExpect((method, params) =>
      callCore(method, { scenarioId: info.id, ...(params as object) }),
    ),
    clock: makeClock(
      () => {
        live.clockShifted = true;
      },
      browserDriver((clock) => callCore("browser.clock", { scenarioId: info.id, ...clock })),
    ),
  };
  return live;
}

function errorOf(e: unknown) {
  if (e instanceof Error) return { message: e.message, stack: e.stack ?? null };
  return { message: String(e), stack: null };
}

async function scenarioStart({ trace, ...info }: ScenarioInfo & { trace?: StepTrace }) {
  const live = makeContext(info);
  if (trace) live.trace = trace;
  contexts.set(info.id, live);
  for (const hook of registry.before) await hook(live.ctx);
  return null;
}

async function scenarioEnd(params: { id: string }) {
  const live = contexts.get(params.id);
  contexts.delete(params.id);
  if (!live) return null;
  try {
    for (const hook of registry.after) await hook(live.ctx);
  } finally {
    try {
      await live.engine.close();
      if (live.stubbed) await removeStubs(live.ctx.scenario.runId, live.ctx.scenario.traceId);
    } finally {
      if (live.clockShifted) await resetClock();
    }
  }
  return null;
}

interface GroupJson {
  start: number | null;
  value: string | null;
  children: GroupJson[];
}

function groupJson(g: { value: string; start?: number; children: readonly any[] }): GroupJson {
  return {
    start: g.start ?? null,
    value: g.value ?? null,
    children: g.children.map(groupJson),
  };
}

/** A Step's return value as JSON, or a string when it cannot be serialized. */
function returned(value: unknown): Json | undefined {
  if (value === undefined) return undefined;
  try {
    return JSON.parse(JSON.stringify(value)) as Json;
  } catch {
    return String(value);
  }
}

async function stepRun(params: {
  scenarioId: string;
  captureValue?: boolean;
  text: string;
  docString?: string | null;
  table?: string[][] | null;
  trace?: StepTrace;
}) {
  const live = contexts.get(params.scenarioId);
  if (!live) throw new Error(`unknown scenario ${params.scenarioId}`);
  if (params.trace) live.trace = params.trace;
  const ctx = live.ctx;

  const matches = compiled
    .map((c) => ({ c, args: c.expression.match(params.text) }))
    .filter((m) => m.args !== null);

  if (matches.length === 0) {
    return { status: "undefined", durationMs: 0 };
  }
  if (matches.length > 1) {
    return {
      status: "ambiguous",
      durationMs: 0,
      candidates: matches.map((m) => `${describe(m.c.def)}  ${m.c.def.location ?? ""}`.trim()),
    };
  }

  const { c, args } = matches[0];
  const definition = compiled.indexOf(c);
  const argumentsJson = args!.map((a) => ({
    group: groupJson(a.group),
    parameterTypeName: a.parameterType.name ?? null,
  }));
  const values = args!.map((a) => a.getValue(null));
  if (params.docString != null) values.push(params.docString);
  if (params.table != null) values.push(params.table);

  const started = performance.now();
  try {
    const result = await c.def.fn(ctx, ...values);
    return {
      status: "passed",
      durationMs: performance.now() - started,
      definition,
      arguments: argumentsJson,
      value: params.captureValue ? (returned(result) ?? null) : null,
    };
  } catch (e) {
    return {
      status: "failed",
      durationMs: performance.now() - started,
      error: errorOf(e),
      definition,
      arguments: argumentsJson,
    };
  }
}

async function dispatch(method: string, params: any): Promise<unknown> {
  switch (method) {
    case "initialize":
      return initialize(params);
    case "scenario.start":
      return scenarioStart(params);
    case "step.run":
      return stepRun(params);
    case "scenario.end":
      return scenarioEnd(params);
    case "shutdown":
      setImmediate(() => process.exit(0));
      return null;
    default: {
      const err = new Error(`unknown method ${method}`) as Error & { code: number };
      err.code = -32601;
      throw err;
    }
  }
}

const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
lines.on("line", (line) => {
  if (!line.trim()) return;
  let msg: Message;
  try {
    msg = JSON.parse(line);
  } catch {
    console.error(`hunt host: ignoring invalid JSON: ${line}`);
    return;
  }

  // Response to a call this host made.
  if (msg.method === undefined && msg.id != null) {
    const waiter = pending.get(Number(msg.id));
    if (!waiter) return;
    pending.delete(Number(msg.id));
    if (msg.error) waiter.reject(new Error(msg.error.message));
    else waiter.resolve(msg.result);
    return;
  }

  // Request from the core.
  const { id, method, params } = msg;
  dispatch(method!, params).then(
    (result) => {
      if (id != null) send({ jsonrpc: "2.0", id, result: (result ?? null) as Json });
    },
    (e) => {
      if (id != null) {
        // Errors of Node have a code too, such as "ERR_ASSERTION", which the core cannot read.
        const code: unknown = e?.code;
        send({
          jsonrpc: "2.0",
          id,
          error: { code: Number.isInteger(code) ? (code as number) : -32603, message: errorOf(e).message },
        });
      }
    },
  );
});
lines.on("close", () => process.exit(0));
