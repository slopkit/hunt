/**
 * Stubs: third-party behavior for one Scenario, registered as Decoy Rules.
 *
 * Every Rule a Scenario registers is labelled with the Scenario run and only
 * matches requests whose `baggage` carries that run's `hunt.trace` entry, so
 * Scenarios running in parallel against one Environment do not see each
 * other's Stubs. The Step Host deletes a Scenario's Rules when it ends.
 *
 * A Stub answers with a fixed `respond` or with a Handler: a Workers-style module
 * (`export default { fetch(request, env) }`) that Decoy runs in its Rule Host or in
 * Embedded Mode (see Decoy's docs/rule-host-protocol.md).
 *
 * Decoy's control API is found through `DECOY_URL`
 * (default `http://127.0.0.1:7411`).
 */

import { resolve } from "node:path";

export type PathMatch = { exact: string } | { prefix: string } | { glob: string };

export interface StubResponse {
  status?: number;
  headers?: Record<string, string | string[]>;
  body?: string;
  body_base64?: string;
  json?: unknown;
  delay_ms?: number;
}

/** A Decoy Handler: code that computes the response. */
export interface StubHandler {
  /** Path of the Handler module. Relative paths are resolved from Hunt's working directory. */
  module: string;
  /** JSON passed to the Handler as `env`. */
  env?: Record<string, unknown>;
  /** `host` runs it in the Rule Host (npm imports work), `embedded` inside Decoy. */
  mode?: "host" | "embedded";
}

interface StubRuleBase {
  /** The third-party host, e.g. `api.stripe.com`. Registered with Decoy if needed. */
  host: string;
  method?: string | string[];
  path?: PathMatch;
  /** Extra header conditions (the Scenario scope is added automatically). */
  headers?: { name: string; equals?: string; contains?: string }[];
  /** Higher wins; among equals the newest Rule wins. */
  priority?: number;
}

/** A Stub with a fixed answer. */
export interface StubRespond extends StubRuleBase {
  respond: StubResponse;
  handler?: never;
}

/** A Stub whose answer comes from code. A string is the Handler's module path. */
export interface StubWithHandler extends StubRuleBase {
  handler: string | StubHandler;
  respond?: never;
}

export type StubRule = StubRespond | StubWithHandler;

export interface StubCall {
  id: string;
  time: string;
  host: string;
  method: string;
  path: string;
  query?: string;
  request: { headers: Record<string, string>; body?: string; body_size: number };
  response: { status: number; headers: Record<string, string>; body?: string };
  rule_id: string | null;
  outcome: "rule" | "fail" | "passthrough" | "default";
}

export interface StubCallFilter {
  host?: string;
  method?: string;
  path?: string;
  path_prefix?: string;
}

export function decoyUrl(): string {
  return (process.env.DECOY_URL ?? "http://127.0.0.1:7411").replace(/\/$/, "");
}

/** Decoy Rule label for one Scenario run. */
export function stubLabel(runId: string, traceId: string): string {
  return `hunt:${runId}:${traceId}`;
}

/** The baggage entry that scopes a Rule to one Scenario run. */
export function scopeEntry(traceId: string): string {
  return `hunt.trace=${traceId}`;
}

async function decoy(method: string, path: string, body?: unknown): Promise<any> {
  const url = `${decoyUrl()}${path}`;
  let res: Response;
  try {
    res = await fetch(url, {
      method,
      headers: body === undefined ? undefined : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch (e) {
    throw new Error(`cannot reach Decoy at ${decoyUrl()} (set DECOY_URL): ${(e as Error).message}`);
  }
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  if (!res.ok) {
    throw new Error(`Decoy ${method} ${path} → ${res.status}: ${data?.error ?? text}`);
  }
  return data;
}

const knownHosts = new Set<string>();

/** Registers `host` as an Intercepted Host unless Decoy already has it. */
export async function ensureHost(host: string): Promise<void> {
  if (knownHosts.has(host)) return;
  try {
    await decoy("GET", `/hosts/${encodeURIComponent(host)}`);
  } catch (e) {
    if (!String((e as Error).message).includes("→ 404")) throw e;
    // Keep Decoy's default Unmatched Policy (`fail`) so a missing Stub is loud.
    await decoy("POST", "/hosts", { name: host });
  }
  knownHosts.add(host);
}

/** The Decoy Rule `handler` value: the module path is made absolute so Decoy finds it. */
export function handlerSpec(handler: string | StubHandler): StubHandler {
  const spec = typeof handler === "string" ? { module: handler } : handler;
  return { ...spec, module: resolve(spec.module) };
}

export async function addStub(rule: StubRule, runId: string, traceId: string): Promise<string> {
  await ensureHost(rule.host);
  const created = await decoy("POST", "/rules", {
    ...rule,
    ...(rule.handler !== undefined ? { handler: handlerSpec(rule.handler) } : {}),
    label: stubLabel(runId, traceId),
    headers: [...(rule.headers ?? []), { name: "baggage", contains: scopeEntry(traceId) }],
  });
  return created.id as string;
}

export async function stubCalls(filter: StubCallFilter, traceId: string): Promise<StubCall[]> {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(filter)) if (v !== undefined) q.set(k, String(v));
  q.append("header", `baggage:${scopeEntry(traceId)}`);
  const data = await decoy("GET", `/calls?${q}`);
  return data.calls as StubCall[];
}

export async function removeStubs(runId: string, traceId: string): Promise<void> {
  const label = encodeURIComponent(stubLabel(runId, traceId));
  await decoy("DELETE", `/rules?label=${label}`);
}
