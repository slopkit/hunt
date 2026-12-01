/**
 * Hunt's browser API. Steps code against this; a Browser Adapter in the hunt
 * core (agent-browser in v1) drives the real browser. Every Scenario run gets
 * its own browser, and every request it makes carries the running Step's
 * `traceparent` and `baggage`.
 */

/** How a Step points at an element. A plain string is a CSS selector. */
export type Target =
  | string
  | { role: string; name?: string }
  | { label: string }
  | { text: string }
  | { placeholder: string }
  | { testid: string }
  | { css: string };

export interface Browser {
  open(url: string): Promise<void>;
  click(target: Target): Promise<void>;
  fill(target: Target, value: string): Promise<void>;
  press(key: string): Promise<void>;
  /** Visible text of an element. */
  text(target: Target): Promise<string>;
  url(): Promise<string>;
  /** Waits until the page shows `text`, matches the URL pattern, or has a CSS match. */
  waitFor(what: { text: string } | { url: string } | { css: string }): Promise<void>;
  /** Runs JavaScript in the page and returns agent-browser's result. */
  eval<T = unknown>(js: string): Promise<T>;
  /** Accessibility tree of the page. */
  snapshot(options?: { interactive?: boolean }): Promise<unknown>;
  /** Saves a screenshot under the run's artifacts and returns its path. */
  screenshot(options?: { name?: string; full?: boolean }): Promise<string>;
  /** Core Web Vitals (LCP, CLS, TTFB, FCP, INP) of the current page. */
  vitals(): Promise<unknown>;
  /** axe-core accessibility audit of the current page. */
  a11y(): Promise<unknown>;
}

type Call = <T>(method: string, params?: unknown) => Promise<T>;

export function makeBrowser(call: Call): Browser {
  return {
    async open(url) {
      await call("browser.open", { url });
    },
    async click(target) {
      await call("browser.click", { target });
    },
    async fill(target, value) {
      await call("browser.fill", { target, value });
    },
    async press(key) {
      await call("browser.press", { key });
    },
    text: (target) => call<string>("browser.text", { target }),
    url: () => call<string>("browser.url"),
    async waitFor(what) {
      await call("browser.waitFor", what);
    },
    async eval<T>(js: string) {
      const data = await call<any>("browser.eval", { js });
      return (data && typeof data === "object" && "result" in data ? data.result : data) as T;
    },
    snapshot: (options) => call("browser.snapshot", options ?? {}),
    async screenshot(options) {
      const r = await call<{ path: string }>("browser.screenshot", options ?? {});
      return r.path;
    },
    vitals: () => call("browser.vitals"),
    a11y: () => call("browser.a11y"),
  };
}
