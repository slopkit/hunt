/**
 * Plays the Scenarios of a SlopKit Hunt suite, and shows each one as it ends.
 *
 * @module
 */
import { define, ui, z, type Test } from "jsr:@slopkit/crank@^0.1";
import { fetched } from "jsr:@slopkit/cram@^0.1";

const outcome = z.object({
  scenario: z.object({ id: z.string().optional(), feature: z.string(), name: z.string() }),
  steps: z.array(z.object({ status: z.string(), step: z.object({ keyword: z.string(), text: z.string() }), error: z.object({ message: z.string() }).nullish() })),
  hook_error: z.object({ message: z.string() }).nullish(),
  duration_ms: z.number(),
});
const pictures = z.array(z.object({ screen: z.string(), state: z.string().nullish(), screenshot: z.string(), scenario_id: z.string().optional() }));

/** One line of `hunt run --json`, and the id of its Scenario. The last line is about the whole run, and gives nothing. */
export function read(line: string): (Test & { readonly id: string | undefined }) | undefined {
  const said: unknown = JSON.parse(line);
  if (typeof said !== "object" || said === null || !("scenario" in said)) return undefined;
  const { scenario, steps, hook_error, duration_ms } = outcome.parse(said);
  const { id } = scenario, name = `${scenario.feature} › ${scenario.name}`, seconds = duration_ms / 1000;
  const bad = steps.find((s) => s.status !== "passed" && s.status !== "skipped");
  if (!bad && !hook_error) return { id, name, status: "pass", seconds };
  const at = bad ? `${bad.step.keyword.trim()} ${bad.step.text}: ${bad.error?.message ?? `the step is ${bad.status}`}` : "";
  return { id, name, status: "fail", seconds, why: [at, hook_error?.message].filter(Boolean).join("\n") };
}

/**
 * Plays Scenarios. With `strict: false` a Scenario may fail without the step
 * failing: it is shown, and counted in `failed`, where a judge can look.
 *
 * With `[server]` in hunt.toml and the secret HUNT_TOKEN in `env`, the run goes
 * to the Hosted Service too, which has the videos.
 */
export const scenarios = define({
  name: "@slopkit/hunt/scenarios",
  about: "Plays Scenarios against the product",
  inputs: {
    folder: z.string().default(".").describe("With hunt.toml"),
    tags: z.string().default("").describe("Such as `@smoke and not @slow`. Without them, all Scenarios"),
    setup: z.string().default("").describe("A command that installs what the Steps need"),
    workers: z.number().int().min(1).default(4),
    url: z.string().default("").describe("Where the product is, for the Steps in HUNT_ENVIRONMENT_URL"),
    version: z.string().default("").describe("Version or channel of Hunt to fetch. Without it, the one on the PATH"),
    affected: z.boolean().default(false).describe("Only what the change can affect, and what `always` says. The rest is counted, not played"),
    always: z.string().default("@smoke").describe("Tags of the Scenarios that every change plays"),
    environment: z.string().default("").describe("Name of the Environment that the product runs in, kept with the run at the Hosted Service"),
    screens: z.enum(["compare", "accept"]).default("compare").describe("What becomes of a Screen that is not in the Baseline: it fails, or it is taken in"),
    strict: z.boolean().default(true),
  },
  run: ({ folder, tags, setup, workers, url, version, affected, always, environment, screens: unknown, strict }) => async (tools) => {
    const { $, attempt, lines, read: file, show } = tools;
    if (setup) await $`cd ${folder} && sh -c ${setup}`;
    const hunt = version ? await fetched(tools, { app: "hunt", domain: "hunt.slopkit.dev", version, folder: `${folder}/.hunt/bin` }) : "hunt";
    let chosen = "", of: number | undefined;
    if (affected) {
      // Without a commit to compare with, everything can be affected.
      const list = JSON.parse(await $`cd ${folder} && mkdir -p .hunt/ci && ${hunt} list --json`) as unknown[];
      of = list.length;
      const said = await $`cd ${folder}
base="\${PILE_BASE:-$(git merge-base HEAD origin/HEAD 2>/dev/null || true)}"
if [ -n "$base" ]; then set -- --diff "$base...HEAD"; else set -- --full; fi
${hunt} select "$@" --always ${always} --out .hunt/ci/selection.txt 2>&1`;
      console.log(said);
      if ((await attempt`test -s ${folder}/.hunt/ci/selection.txt`).code !== 0) {
        show.tests("Scenarios", [], of);
        return { passed: 0, failed: 0 };
      }
      chosen = ".hunt/ci/selection.txt";
    }
    const tests: Test[] = [], names = new Map<string, string>();
    let broke: unknown;
    try {
      // In a container the browser cannot make its own sandbox, and finds no fonts by itself.
      for await (const line of lines`cd ${folder}
[ -z ${url} ] || export HUNT_ENVIRONMENT_URL=${url}
# Browsers of its own, which end by themselves when Hunt is killed. The path is short because that of a socket has to be.
export AGENT_BROWSER_SOCKET_DIR="\${AGENT_BROWSER_SOCKET_DIR:-$(mktemp -d /tmp/hunt.XXXXXX)}" AGENT_BROWSER_IDLE_TIMEOUT_MS="\${AGENT_BROWSER_IDLE_TIMEOUT_MS:-60000}"
if [ -z "\${AGENT_BROWSER_EXECUTABLE_PATH:-}" ] && found="$(command -v chromium)"; then export AGENT_BROWSER_EXECUTABLE_PATH="$found"; fi
if [ ! -e /etc/fonts/fonts.conf ] && [ -z "\${FONTCONFIG_FILE:-}" ]; then
  export AGENT_BROWSER_ARGS="\${AGENT_BROWSER_ARGS:---no-sandbox}" FONTCONFIG_FILE="$(mktemp)"
  { echo '<fontconfig>'; for d in /nix/store/*/share/fonts; do echo "<dir>$d</dir>"; done; echo '<cachedir prefix="xdg">fontconfig</cachedir></fontconfig>'; } > "$FONTCONFIG_FILE"
fi
mkdir -p .hunt/ci
set -- --json --workers ${workers} --messages .hunt/ci/messages.ndjson
[ ${unknown} = accept ] || set -- "$@" --ci
[ -z ${tags} ] || set -- "$@" --tags ${tags}
[ -z ${chosen} ] || set -- "$@" --scenarios-from ${chosen}
exec ${hunt} run "$@"`) {
        if (!line.startsWith("{")) continue;
        const now = read(line);
        if (!now) continue;
        const { id, ...test } = now;
        if (id) names.set(id, test.name);
        tests.push(test);
        console.log(`${now.status === "fail" ? "✗" : "✓"} ${now.name}`);
        show.tests("Scenarios", tests, of);
      }
    } catch (error) {
      broke = error;
    }
    const newest = (await attempt`cd ${folder} && ls -td .hunt/runs/*/ 2>/dev/null | head -n 1`).out;
    const screens = new Map<string, { path: string; by: Set<string> }>();
    if (newest) for (const s of await file(`${folder}/${newest}screens.json`, pictures).catch(() => [])) {
      const name = [s.screen, s.state].filter(Boolean).join(", "), had = screens.get(name) ?? { path: s.screenshot, by: new Set() };
      const by = names.get(s.scenario_id ?? "");
      if (by) had.by.add(by);
      screens.set(name, had);
    }
    for (const [name, { path, by }] of screens) show.screen(name, path, [...by]);
    // The result is that of the Scenarios, whatever becomes of the rest.
    let there = "";
    if (tests.length > 0 && (await attempt`[ -n "$HUNT_TOKEN" ] && grep -q '^\[server\]' ${folder}/hunt.toml`).code === 0) {
      const { code, out } = await attempt`cd ${folder} && set -- --messages .hunt/ci/messages.ndjson && { [ -z ${environment} ] || set -- "$@" --environment ${environment}; } && ${hunt} upload --json "$@"`;
      if (code === 0) show.note("At the Hosted Service", there = JSON.parse(out.split("\n").at(-1)!).runUrl);
      else console.log("The run could not be uploaded to the Hosted Service");
    }
    const failed = tests.filter((t) => t.status === "fail");
    if (failed.length > 0) {
      const { out } = await attempt`cd ${folder} && rm -rf .hunt/page && ${hunt} page --out .hunt/page --messages .hunt/ci/messages.ndjson --run-url ${there} --environment ${environment} >&2 && ls .hunt/page/*.html`;
      if (out) show.file("What failed", `${folder}/${out}`);
    }
    if (tests.length === 0) throw broke ?? new Error(`No Scenario fits ${tags || "this suite"}`);
    if (broke && failed.length === 0) throw broke;
    if (strict && failed.length > 0) throw new Error(`${failed.length} of ${tests.length} Scenarios failed\n\n${failed.map((t) => `${t.name}\n  ${"why" in t ? t.why : ""}`).join("\n\n")}`);
    return { passed: tests.length - failed.length, failed: failed.length };
  },
  options: { timeout: "1h" },
  views: {
    setup: (f) => ui.stack(ui.input("Folder", f.folder), ui.input("Tags", f.tags), ui.input("Setup", f.setup), ui.input("At the same time", f.workers), ui.input("Address of the product", f.url), ui.choice("New Screens", f.screens, { compare: "Fail", accept: "Are taken in" }), ui.input("Version of Hunt", f.version), ui.input("Environment", f.environment)),
    status: () => ui.text("Plays Scenarios against the product"),
  },
});
