/**
 * The engine behind `ctx.browser`, for Steps that need more than its calls: a
 * second connection, by Playwright, to the browser that agent-browser drives.
 */

import { createRequire } from "node:module";
import { join } from "node:path";
import type { Emulation } from "./browser.ts";

type Call = <T>(method: string, params?: unknown) => Promise<T>;

// As much of Playwright as is used here. The project brings its own.
interface Page {
  isClosed(): boolean;
  emulateMedia(options: { colorScheme?: "light" | "dark" }): Promise<void>;
}
interface PageContext {
  pages(): Page[];
  newCDPSession(page: Page): Promise<{
    send(method: string): Promise<{ targetInfo: { targetId: string } }>;
    detach(): Promise<void>;
  }>;
}
interface Connected {
  contexts(): PageContext[];
  close(): Promise<void>;
}
interface Playwright {
  chromium: { connectOverCDP(url: string): Promise<Connected> };
}

function load(): Playwright {
  // The Step Host runs in the directory of hunt.toml.
  const require = createRequire(join(process.cwd(), "package.json"));
  for (const name of ["playwright-core", "playwright", "@playwright/test"]) {
    try {
      return require(name) as Playwright;
    } catch (e) {
      if ((e as { code?: string }).code !== "MODULE_NOT_FOUND") throw e;
    }
  }
  throw new Error("ctx.browser.playwright() needs Playwright in the project: npm install -D playwright-core");
}

export class Engine {
  #call: Call;
  #browser: Connected | undefined;
  #page: Promise<Page> | undefined;
  #colorScheme: Emulation["colorScheme"];

  constructor(call: Call) {
    this.#call = call;
  }

  async page(): Promise<Page> {
    const known = await this.#page;
    if (known && !known.isClosed()) return known;
    this.#page = this.#attach();
    // The next call tries again.
    this.#page.catch(() => (this.#page = undefined));
    return this.#page;
  }

  /** Playwright brings a color scheme of its own, so it has to know Hunt's. */
  async emulated(options: Emulation): Promise<void> {
    if (!options.colorScheme) return;
    this.#colorScheme = options.colorScheme;
    await (await this.#page)?.emulateMedia({ colorScheme: options.colorScheme });
  }

  async close(): Promise<void> {
    const browser = this.#browser;
    this.#browser = this.#page = undefined;
    // Only disconnects: the browser is Hunt's to close.
    await browser?.close().catch(() => {});
  }

  async #attach(): Promise<Page> {
    const { chromium } = load();
    const { cdpUrl, targetId } = await this.#call<{ cdpUrl: string; targetId: string }>("browser.engine");
    this.#browser ??= await chromium.connectOverCDP(cdpUrl);
    for (const context of this.#browser.contexts()) {
      for (const page of context.pages()) {
        const session = await context.newCDPSession(page);
        const { targetInfo } = await session.send("Target.getTargetInfo");
        await session.detach();
        if (targetInfo.targetId !== targetId) continue;
        if (this.#colorScheme) await page.emulateMedia({ colorScheme: this.#colorScheme });
        return page;
      }
    }
    throw new Error("Playwright does not see the tab that agent-browser shows");
  }
}
