// Hunt's Playwright Browser Adapter. `hunt` runs this in Node.js with the
// options as its argument and talks to it over stdin and stdout, one JSON
// message per line: { id, session, args } in, { id, data } or { id, error }
// out. `args` are agent-browser commands; see crates/hunt-core/src/browser.rs.
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const options = JSON.parse(process.argv.at(-1));
const require = createRequire(join(options.root, "package.json"));

// stdout belongs to the protocol.
console.log = console.info = console.debug = console.error;

/** Longest an action or a wait may take. Hunt's Step timeout is 30 s by default. */
const TIMEOUT = 15_000;

function load() {
  for (const name of ["playwright", "playwright-core", "@playwright/test"]) {
    try {
      return require(name);
    } catch (e) {
      if (e.code !== "MODULE_NOT_FOUND") throw e;
    }
  }
  throw new Error(
    `[browser] adapter = "playwright" needs Playwright in ${options.root}: ` +
      `npm install -D playwright && npx playwright install ${options.engine}`,
  );
}

/** `[browser] args`: a few flags of Hunt's own, the rest goes to the browser. */
function launchOptions() {
  const launch = { headless: true, args: [] };
  let cdp;
  const args = [...options.args];
  while (args.length) {
    const arg = args.shift();
    if (arg === "--headed") launch.headless = false;
    else if (arg === "--proxy") launch.proxy = { server: args.shift() };
    else if (arg === "--executable-path") launch.executablePath = args.shift();
    else if (arg === "--channel") launch.channel = args.shift();
    else if (arg === "--cdp") cdp = args.shift();
    else launch.args.push(arg);
  }
  return { launch, cdp: /^\d+$/.test(cdp ?? "") ? `http://127.0.0.1:${cdp}` : cdp };
}

let browser;
function getBrowser() {
  browser ??= (async () => {
    const type = load()[options.engine];
    const { launch, cdp } = launchOptions();
    return cdp ? type.connectOverCDP(cdp) : type.launch(launch);
  })();
  return browser;
}

function run(command, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: ["ignore", "ignore", "pipe"] });
    let stderr = "";
    child.stderr.on("data", (d) => (stderr += d));
    child.on("error", (e) => reject(new Error(`cannot run ${command}: ${e.message}`)));
    child.on("close", (code) =>
      code === 0 ? resolve() : reject(new Error(`${command} failed: ${stderr.trim().split("\n").at(-1)}`)),
    );
  });
}

/** One Scenario's browser context. It is created by the first page command. */
class Session {
  headers = {};
  clock = null;
  video = null;
  viewport = { width: 1280, height: 720 };
  colorScheme = undefined;

  async page() {
    this.opening ??= this.open();
    await this.opening;
    if (this.current.isClosed()) {
      this.current = this.context.pages().at(-1) ?? (await this.context.newPage());
    }
    return this.current;
  }

  async open() {
    const b = await getBrowser();
    const base = { extraHTTPHeaders: this.headers, viewport: this.viewport, colorScheme: this.colorScheme };
    if (this.video) {
      try {
        this.context = await b.newContext({ ...base, recordVideo: { dir: this.video.dir, size: base.viewport } });
        this.current = await this.context.newPage();
      } catch (e) {
        // Playwright records with its own ffmpeg; without it, go on unrecorded.
        this.video.error = e.message.split("\n")[0];
        await this.context?.close().catch(() => {});
        this.context = null;
      }
    }
    this.context ??= await b.newContext(base);
    this.context.setDefaultTimeout(TIMEOUT);
    if (this.clock) await this.context.addInitScript({ content: this.clock });
    this.context.on("page", (page) => {
      this.watch(page);
      // A tab opened later begins with what the context was made with.
      if (this.viewport !== base.viewport) page.setViewportSize(this.viewport).catch(() => {});
      if (this.colorScheme !== base.colorScheme) page.emulateMedia({ colorScheme: this.colorScheme }).catch(() => {});
    });
    this.current ??= await this.context.newPage();
    this.watch(this.current);
  }

  watch(page) {
    page.on("worker", (worker) => this.clock && worker.evaluate(this.clock).catch(() => {}));
  }

  async setClock(script) {
    this.clock = script;
    if (!this.opening) return;
    await this.opening;
    // Later init scripts run after earlier ones, so the newest state wins.
    await this.context.addInitScript({ content: script });
    const places = this.context.pages().flatMap((p) => [...p.frames(), ...p.workers()]);
    await Promise.all(places.map((p) => p.evaluate(script).catch(ignoreGone)));
  }

  /** `set viewport W H [SCALE]` and `set media dark|light`, now and for later tabs. */
  async emulate([what, ...values]) {
    if (what === "media") {
      this.colorScheme = values[0];
    } else {
      const [width, height, scale = 1] = values.map(Number);
      if (scale !== 1) throw new Error("with Playwright a page's scale cannot change: leave it out");
      this.viewport = { width, height };
    }
    if (!this.opening) return;
    await this.opening;
    for (const page of this.context.pages()) {
      if (what === "media") await page.emulateMedia({ colorScheme: this.colorScheme });
      else await page.setViewportSize(this.viewport);
    }
  }

  async close() {
    await this.opening?.catch(() => {});
    await this.context?.close();
    this.context = null;
  }
}

/** A frame that navigates or closes gets the clock from the init script. */
function ignoreGone(e) {
  if (!/detached|closed|destroyed|navigation/i.test(e.message)) throw e;
}

const sessions = new Map();

function locate(page, [kind, what, action, ...rest]) {
  const at = rest.indexOf("--name");
  const name = at >= 0 ? rest[at + 1] : undefined;
  const value = at === 0 ? undefined : rest[0];
  const by = {
    role: () => page.getByRole(what, name === undefined ? {} : { name }),
    label: () => page.getByLabel(what),
    text: () => page.getByText(what),
    placeholder: () => page.getByPlaceholder(what),
    testid: () => page.getByTestId(what),
  }[kind];
  if (!by) throw new Error(`unknown target ${kind}`);
  return { locator: by().first(), action, value };
}

async function act(locator, action, value) {
  if (action === "click") await locator.click();
  else if (action === "fill") await locator.fill(value ?? "");
  else if (action === "text") return { text: await locator.innerText() };
  else throw new Error(`unknown action ${action}`);
  return {};
}

async function wait(page, args) {
  if (args[0] === "--text") {
    await page.waitForFunction((t) => document.body?.innerText.includes(t), args[1]);
  } else if (args[0] === "--url") {
    await page.waitForURL(args[1]);
  } else {
    await page.locator(args[0]).first().waitFor();
  }
  return {};
}

const INTERACTIVE =
  /^\s*- '?(button|link|textbox|searchbox|checkbox|radio|combobox|listbox|option|switch|slider|spinbutton|tab|menuitem)\b/;

async function snapshot(page, interactive) {
  const text = await page.locator("body").ariaSnapshot();
  return {
    snapshot: interactive
      ? text.split("\n").filter((l) => INTERACTIVE.test(l)).map((l) => l.trim()).join("\n")
      : text,
  };
}

/** Compares two PNGs in a blank page, and draws the pixels that differ in red. */
async function diffImages(session, baseline, actual, output) {
  const page = await session.context.newPage();
  try {
    const result = await page.evaluate(
      async ([a, b]) => {
        const pixels = async (base64) => {
          const image = new Image();
          image.src = `data:image/png;base64,${base64}`;
          await image.decode();
          const canvas = document.createElement("canvas");
          canvas.width = image.naturalWidth;
          canvas.height = image.naturalHeight;
          const c = canvas.getContext("2d", { willReadFrequently: true });
          c.drawImage(image, 0, 0);
          return { canvas, c, data: c.getImageData(0, 0, canvas.width, canvas.height) };
        };
        const [x, y] = [await pixels(a), await pixels(b)];
        const [w, h] = [y.canvas.width, y.canvas.height];
        if (x.canvas.width !== w || x.canvas.height !== h) {
          return {
            dimensionMismatch: {
              expected: { width: x.canvas.width, height: x.canvas.height },
              actual: { width: w, height: h },
            },
          };
        }
        const [p, q] = [x.data.data, y.data.data];
        // A tenth of the distance from black to white, as agent-browser has it.
        const limit = (0.1 * 255) ** 2 * 3;
        let different = 0;
        for (let i = 0; i < p.length; i += 4) {
          const d = (p[i] - q[i]) ** 2 + (p[i + 1] - q[i + 1]) ** 2 + (p[i + 2] - q[i + 2]) ** 2;
          const changed = d > limit;
          if (changed) different++;
          const grey = 255 - (255 - (q[i] + q[i + 1] + q[i + 2]) / 3) * 0.3;
          q[i] = changed ? 255 : grey;
          q[i + 1] = changed ? 0 : grey;
          q[i + 2] = changed ? 0 : grey;
        }
        y.c.putImageData(y.data, 0, 0);
        return { different, total: w * h, image: y.canvas.toDataURL("image/png").split(",")[1] };
      },
      [baseline, actual].map((b) => b.toString("base64")),
    );
    if (result.dimensionMismatch) {
      return { match: false, mismatchPercentage: 100, dimensionMismatch: result.dimensionMismatch };
    }
    if (output) await writeFile(output, Buffer.from(result.image, "base64"));
    return {
      match: result.different === 0,
      mismatchPercentage: (100 * result.different) / result.total,
      differentPixels: result.different,
      totalPixels: result.total,
      dimensionMismatch: null,
      diffPath: output,
    };
  } finally {
    await page.close();
  }
}

/** Web Vitals so far. LCP, CLS and INP exist in Chromium only. */
function vitals(page) {
  return page.evaluate(async () => {
    const entries = (type, extra = {}) =>
      new Promise((resolve) => {
        if (!PerformanceObserver.supportedEntryTypes.includes(type)) return resolve(null);
        const seen = [];
        const observer = new PerformanceObserver((list) => seen.push(...list.getEntries()));
        observer.observe({ type, buffered: true, ...extra });
        setTimeout(() => (observer.disconnect(), resolve(seen)), 100);
      });
    const [lcp, shifts, events] = await Promise.all([
      entries("largest-contentful-paint"),
      entries("layout-shift"),
      entries("event", { durationThreshold: 16 }),
    ]);
    const last = lcp?.at(-1);
    const inputs = events?.filter((e) => e.interactionId) ?? [];
    return {
      url: location.href,
      ttfb: performance.getEntriesByType("navigation")[0]?.responseStart ?? null,
      fcp: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? null,
      lcp: last
        ? { startTime: last.startTime, size: last.size, element: last.element?.localName ?? null, url: last.url || null }
        : null,
      cls: shifts && { score: shifts.filter((s) => !s.hadRecentInput).reduce((n, s) => n + s.value, 0) },
      inp: inputs.length ? Math.max(...inputs.map((e) => e.duration)) : null,
    };
  });
}

async function a11y(page) {
  let source;
  try {
    source = await readFile(require.resolve("axe-core/axe.min.js"), "utf8");
  } catch {
    throw new Error("ctx.browser.a11y() with Playwright needs axe-core in the project: npm install -D axe-core");
  }
  await page.evaluate(source);
  return page.evaluate(async () => {
    const r = await globalThis.axe.run();
    const brief = (rules) =>
      rules.map(({ nodes, ...rule }) => ({
        ...rule,
        nodeCount: nodes.length,
        nodes: nodes.map((n) => ({ target: n.target, html: n.html, failureSummary: n.failureSummary })),
      }));
    return {
      axeVersion: r.testEngine.version,
      counts: {
        violations: r.violations.length,
        incomplete: r.incomplete.length,
        passes: r.passes.length,
        inapplicable: r.inapplicable.length,
      },
      violations: brief(r.violations),
      incomplete: brief(r.incomplete),
    };
  });
}

async function record(session, [action, path]) {
  if (action === "start") {
    await run("ffmpeg", ["-version"]);
    session.video = { path, dir: await mkdtemp(join(tmpdir(), "hunt-playwright-")) };
    return {};
  }
  const { video } = session;
  try {
    if (video.error) throw new Error(video.error);
    const recording = session.current?.video();
    await session.close(); // Playwright finishes the file when the context closes.
    if (!recording) throw new Error("nothing was recorded");
    await run("ffmpeg", [
      ...["-y", "-loglevel", "error", "-i", await recording.path()],
      ...["-r", "15", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart", video.path],
    ]);
    return { path: video.path };
  } finally {
    await rm(video.dir, { recursive: true, force: true });
  }
}

const flag = (args, name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);

async function command(session, [name, ...args]) {
  switch (name) {
    case "set": {
      if (args[0] === "viewport" || args[0] === "media") return (await session.emulate(args)) ?? {};
      if (args[0] !== "headers") throw new Error(`unknown setting ${args[0]}`);
      session.headers = JSON.parse(args[1]);
      await session.opening;
      await session.context?.setExtraHTTPHeaders(session.headers);
      return {};
    }
    case "record":
      return record(session, args);
    case "clock":
      return (await session.setClock(args[0])) ?? {};
    case "close":
      return (await session.close()) ?? {};
  }
  const page = await session.page();
  switch (name) {
    case "open":
      await page.goto(args[0]);
      return { url: page.url(), title: await page.title() };
    case "click":
    case "fill":
      return act(page.locator(args[0]).first(), name, args[1]);
    case "find": {
      const { locator, action, value } = locate(page, args);
      return act(locator, action, value);
    }
    case "get":
      if (args[0] === "url") return { url: page.url() };
      return act(page.locator(args[1]).first(), args[0]);
    case "wait":
      return wait(page, args);
    case "press":
      await page.keyboard.press(args[0]);
      return {};
    case "eval":
      return { result: (await page.evaluate(args[0])) ?? null };
    case "snapshot":
      return snapshot(page, args.includes("-i"));
    case "screenshot":
      await page.screenshot({ path: args[0], fullPage: args.includes("--full") });
      return { path: args[0] };
    case "diff": {
      const actual = await page.screenshot({ fullPage: args.includes("--full") });
      return diffImages(session, await readFile(flag(args, "--baseline")), actual, flag(args, "--output"));
    }
    case "vitals":
      return vitals(page);
    case "a11y":
      return a11y(page);
    default:
      throw new Error(`the Playwright Adapter does not know ${name}`);
  }
}

const answer = (message) => process.stdout.write(JSON.stringify(message) + "\n");

createInterface({ input: process.stdin })
  .on("line", async (line) => {
    const { id, session: name, args } = JSON.parse(line);
    if (!sessions.has(name)) sessions.set(name, new Session());
    try {
      answer({ id, data: await command(sessions.get(name), args) });
    } catch (e) {
      // Playwright's messages carry a call log after the first paragraph.
      answer({ id, error: String(e?.message ?? e).split("\nCall log:")[0].trim() });
    }
    if (args[0] === "close") sessions.delete(name);
  })
  .on("close", async () => {
    await (await browser?.catch(() => null))?.close().catch(() => {});
    process.exit(0);
  });
