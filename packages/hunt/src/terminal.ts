/**
 * Tapes from Steps: `ctx.terminal.tape("tapes/download.tape")` plays a VHS
 * Tape in a recorded shell (see Hunt's docs/terminal.md), checks its
 * `Expect`, `ExpectNot` and `ExpectExit` lines, and returns the result with
 * the recording, videos and player page.
 */

export interface TapeCommand {
  index: number;
  command: string;
  hidden: boolean;
  /** Start in the recording, seconds. */
  at: number | null;
  duration: number | null;
  exit: number | null;
  /** Rendered output text. */
  output: string | null;
}

export interface TapeExpectation {
  command: number;
  expectation: string;
  /** `file:line` of the directive. */
  at: string;
  passed: boolean;
  message: string | null;
  time: number | null;
}

export interface TapeRun {
  name: string;
  tape: string;
  passed: boolean;
  error: string | null;
  durationMs: number;
  commands: TapeCommand[];
  expectations: TapeExpectation[];
  dir: string;
  /** The asciicast recording. */
  cast: string | null;
  /** Videos and other VHS outputs. */
  outputs: string[];
  /** HTML page playing the recording. */
  page: string;
}

export interface TapeOptions {
  /** Throw when an expectation failed or the Tape did not run (default true). */
  check?: boolean;
}

export interface Terminal {
  /** Plays a Tape (path relative to hunt.toml). */
  tape(path: string, options?: TapeOptions): Promise<TapeRun>;
}

type Call = <T>(method: string, params?: unknown) => Promise<T>;

export function makeTerminal(call: Call): Terminal {
  return {
    async tape(path, options = {}) {
      const run = await call<TapeRun>("terminal.tape", { path });
      if (options.check !== false && !run.passed) {
        const failed = run.expectations
          .filter((e) => !e.passed)
          .map((e) => `  ✗ ${e.expectation} (${e.at})${e.message ? `\n    ${e.message.replace(/\n/g, "\n    ")}` : ""}`);
        const lines = [`Tape ${run.tape} failed`, ...(run.error ? [`  ${run.error}`] : []), ...failed, `  Player: ${run.page}`];
        throw new Error(lines.join("\n"));
      }
      return run;
    },
  };
}
