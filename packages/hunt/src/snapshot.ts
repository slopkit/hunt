/**
 * Snapshots and Screens.
 *
 * A data Snapshot is a value from the UI, an API or a database, turned into
 * text by the Serializers and compared by Hunt core with the Baseline in
 * `__snapshots__/<feature>.snap`. A Screen's screenshot is a Snapshot taken
 * automatically when a Step says it reached the Screen.
 */

/** Turns a value into its Snapshot text, like a Jest snapshot serializer. */
export interface SerializerDefinition {
  /** Whether this Serializer handles `value`. */
  test(value: unknown): boolean;
  /** `print` serializes nested values with all Serializers. */
  serialize(value: any, print: (value: unknown) => string, indent: string): string;
}

const KEY = Symbol.for("@slopkit/hunt/serializers");
const globalSerializers = globalThis as unknown as Record<symbol, SerializerDefinition[]>;
const serializers: SerializerDefinition[] = (globalSerializers[KEY] ??= []);

/** Adds a Serializer. Later ones win. Call it from a Step file. */
export function Serializer(serializer: SerializerDefinition): void {
  serializers.unshift(serializer);
}

/** Replaces values at the given keys, at any depth, with a placeholder. */
export function hideKeys(keys: string[], placeholder = "[hidden]"): SerializerDefinition {
  const set = new Set(keys);
  const marker = Symbol("hidden");
  return {
    test: (v) =>
      typeof v === "object" && v !== null && !Array.isArray(v) && !(marker in v) &&
      Object.keys(v).some((k) => set.has(k)),
    serialize(v, print) {
      const copy: Record<string | symbol, unknown> = { [marker]: true };
      for (const [k, val] of Object.entries(v)) copy[k] = set.has(k) ? placeholder : val;
      return print(copy);
    },
  };
}

/** Serializes a value to stable, readable Snapshot text. */
export function serialize(value: unknown, indent = ""): string {
  for (const s of serializers) {
    if (s.test(value)) return s.serialize(value, (v) => serialize(v, indent), indent);
  }
  const inner = indent + "  ";
  if (value === undefined) return "undefined";
  if (value === null) return "null";
  if (typeof value === "string") return indent === "" ? value : JSON.stringify(value);
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  if (typeof value === "bigint") return `${value}n`;
  if (value instanceof Date) return `Date(${value.toISOString()})`;
  if (Array.isArray(value)) {
    if (value.length === 0) return "[]";
    return `[\n${value.map((v) => inner + serialize(v, inner)).join(",\n")},\n${indent}]`;
  }
  if (value instanceof Map) {
    return serialize(Object.fromEntries([...value.entries()].map(([k, v]) => [String(k), v])), indent);
  }
  if (typeof value === "object") {
    const keys = Object.keys(value as object).sort();
    if (keys.length === 0) return "{}";
    const body = keys
      .map((k) => `${inner}${JSON.stringify(k)}: ${serialize((value as any)[k], inner)}`)
      .join(",\n");
    return `{\n${body},\n${indent}}`;
  }
  return String(value);
}

/** A line diff of expected and received text, for failure messages. */
export function diffLines(expected: string, actual: string): string {
  const a = expected.split("\n");
  const b = actual.split("\n");
  // Longest common subsequence, fine for Snapshot-sized text.
  const lcs = Array.from({ length: a.length + 1 }, () => Array.from({ length: b.length + 1 }, () => 0));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      lcs[i][j] = a[i] === b[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
  const out: string[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      out.push(`  ${a[i++]}`);
      j++;
    } else if (j < b.length && (i === a.length || lcs[i][j + 1] >= lcs[i + 1][j])) {
      out.push(`+ ${b[j++]}`);
    } else {
      out.push(`- ${a[i++]}`);
    }
  }
  return out.join("\n");
}

export type SnapshotOutcome = "matched" | "written" | "updated" | "mismatch" | "unrecorded" | "unverified";

export interface ScreenOptions {
  /** CSS selectors hidden behind grey boxes in the screenshot (changing data), also in open shadow roots. */
  mask?: string[];
  /** Whole page instead of the viewport. */
  full?: boolean;
  /**
   * `false` for a Screen whose content is different in every run: its
   * screenshot is kept with the run, but is no Snapshot. Default `true`.
   */
  compare?: boolean;
}

export interface ScreenResult {
  screen: string;
  key?: string;
  outcome: SnapshotOutcome | null;
  screenshot?: string;
  mismatchPercent?: number;
  diff?: string;
}

export interface Expectation {
  /** Compares the serialized value with the Baseline (written on first run). */
  toMatchSnapshot(name?: string): Promise<void>;
  /**
   * Compares the serialized value with the template literal passed in, which
   * Hunt writes into the Step file the first time (and with `-u`). The value
   * must be the same in every Scenario that runs this Step. `await` it rather
   * than returning it: Bun drops a tail call's caller from the stack.
   */
  toMatchInlineSnapshot(snapshot?: string): Promise<void>;
}

/** This package's directory (dist, or src through source maps), to skip its frames. */
const OWN_DIR = new URL("..", import.meta.url).pathname;

/** Where `toMatchInlineSnapshot` was called from: file, line and column. */
export function callSite(stack: string, ownDir = OWN_DIR) {
  for (const line of stack.split("\n").slice(1)) {
    const m = /(?:\(|at )((?:file:\/\/)?\/[^()]*?):(\d+):(\d+)\)?\s*$/.exec(line.trim());
    if (!m) continue;
    const file = m[1].startsWith("file://") ? decodeURIComponent(new URL(m[1]).pathname) : m[1];
    if (file.startsWith(ownDir)) continue;
    return { file, line: Number(m[2]), column: Number(m[3]) };
  }
  return null;
}

/** Jest's inline formatting: drops the first and last line breaks and the common indent. */
export function dedent(text: string): string {
  if (!text.startsWith("\n")) return text;
  const lines = text.slice(1).replace(/\n[ \t]*$/, "").split("\n");
  const indent = Math.min(
    ...lines.filter((l) => l.trim() !== "").map((l) => l.length - l.trimStart().length),
  );
  return lines.map((l) => l.slice(Number.isFinite(indent) ? indent : 0)).join("\n");
}

type Call = <T>(method: string, params?: unknown) => Promise<T>;

export function makeExpect(call: Call) {
  return (value: unknown): Expectation => ({
    async toMatchSnapshot(name?: string) {
      const text = serialize(value);
      const r = await call<{ outcome: SnapshotOutcome; key: string; expected: string | null }>(
        "snapshot.match",
        { name, value: text },
      );
      if (r.outcome !== "mismatch") return;
      if (r.expected === null) {
        throw new Error(`Snapshot "${r.key}" is not in the Baseline (--ci writes none)`);
      }
      throw new Error(
        `Snapshot "${r.key}" does not match (- Baseline, + this run; accept with hunt run -u):\n` +
          diffLines(r.expected, text),
      );
    },
    // Not async: the call site must be read before the first await.
    toMatchInlineSnapshot(snapshot?: string) {
      const stack = new Error().stack ?? "";
      const site = callSite(stack);
      const text = serialize(value);
      const expected = snapshot === undefined ? null : dedent(snapshot);
      if (!site) return Promise.reject(new Error(
            "cannot tell where toMatchInlineSnapshot was called from. Bun drops the caller " +
              "of a tail call: write `await ctx.expect(...).toMatchInlineSnapshot()`, " +
              "not `return ...`",
          ));
      return call<{ outcome: SnapshotOutcome; key: string; expected: string | null }>(
        "snapshot.inline",
        { ...site, value: text, expected },
      ).then((r) => {
        if (r.outcome !== "mismatch") return;
        if (r.expected === null) {
          throw new Error(`Inline Snapshot at ${r.key} is empty (--ci writes none)`);
        }
        throw new Error(
          `Inline Snapshot at ${r.key} does not match (- Baseline, + this run; accept with hunt run -u):\n` +
            diffLines(r.expected, text),
        );
      });
    },
  });
}

export function makeScreen(call: Call) {
  return async (name: string, state?: string, options: ScreenOptions = {}): Promise<ScreenResult> => {
    const r = await call<ScreenResult>("screen.reached", { name, state, ...options });
    if (r.outcome === "mismatch") {
      const how =
        r.mismatchPercent === undefined || r.mismatchPercent === null
          ? "is not in the Baseline (--ci writes none)"
          : `differs from the Baseline in ${r.mismatchPercent.toFixed(3)}% of pixels (diff: ${r.diff})`;
      throw new Error(`Screen "${r.screen}" screenshot ${how}; accept with hunt run -u`);
    }
    return r;
  };
}
