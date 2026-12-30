# Snapshots and Screens

Jest-style Snapshots. Decisions: [the Snapshots ADR](adr/2026-12-01-jest-style-snapshots-adr.md).

## Data Snapshots

```ts
Then("the charge request is right", async (ctx) => {
  await ctx.expect(request).toMatchSnapshot("charge request");   // named
  await ctx.expect(account).toMatchSnapshot();                   // numbered: "<Scenario> 1", "<Scenario> 2"
});
```

A value is serialized to stable text (object keys sorted, two-space indents, top-level strings as they are) and compared with `__snapshots__/<feature file>.snap` next to the `.feature` file. The file uses Jest's format, keyed by `<Scenario name> › <Snapshot name>`. Two Scenarios (or Outline rows) with the same name cannot share a Snapshot: give them different names.

### Inline Snapshots

```ts
Then("the plan is right", async (ctx) => {
  await ctx.expect({ plan, limits }).toMatchInlineSnapshot();
});
```

The first run writes the serialized value into the call, as a template literal indented under it (one-line values stay on one line). After that it is compared like any Snapshot, and `-u` rewrites it. Hunt finds the call from the stack trace, so the Step file must be the source file the runtime reports (node, bun and deno all do for `.ts`).

- `await` the call. Bun drops a tail call's caller from the stack, so `return ctx.expect(...).toMatchInlineSnapshot()` cannot be found there.
- One call site holds one value. Every Scenario that runs the Step must produce the same value, or the run fails; use `toMatchSnapshot` for values that differ per Scenario.

### Serializers

```ts
import { Serializer, hideKeys } from "@slopkit/hunt";

Serializer(hideKeys(["id", "created_at"]));            // "[hidden]" at any depth
Serializer({
  test: (v) => v instanceof Money,
  serialize: (v: Money, print) => `Money(${v.cents} ${v.currency})`,
});
```

Serializers apply at every level of a value; later ones win. `print` serializes nested values with all of them.

## Screens

```ts
Then("they see the {string} Screen", async (ctx, screen: string) => {
  await ctx.browser.waitFor({ css: `body[data-screen="${screen}"]` });
  await ctx.screen(screen, undefined, { mask: ["time", ".email"] });
});
// ctx.screen(name, state?, { mask?: string[], full?: boolean, compare?: boolean })
```

`ctx.screen` declares that the Scenario reached a Screen (and Screen State). Hunt records it in `<artifacts>/<run>/screens.json` (the Experience Map's input) and, when the Scenario has a browser open, takes the Screen's screenshot as a Snapshot, `<Scenario> › screen <name> · <state>`.

- `mask` replaces the text of matching elements with a fixed placeholder on a grey box, so values that change every run (emails, dates, ids) change neither the pixels nor the layout. Its selectors also match inside open shadow roots, each within one root.
- `compare: false` is for a Screen that is different in every run, for example one full of times. Its screenshot is kept with the run and shown on the Experience Map, but it is no Snapshot, so nobody notices when it changes. Prefer `mask` where a few places change.
- The `.snap` file stores `image sha256:<hex>`. The image goes to the media store, `[snapshots] media` in `hunt.toml` (default `.hunt/media`, a local cache of the [hosted service](hosted.md)'s media).
- The same hash matches. A different hash is compared pixel by pixel with the Baseline image (by the Browser Adapter) and matches when at most `[snapshots] tolerance_percent` of pixels differ (default `0`). A failure names the percentage and a diff image.
- When the Baseline image is not in the media store (another machine without a `[server]`, see [hosted.md](hosted.md)), a differing screenshot is reported as **unverified** and **fails** the Step, since nobody can tell what changed. Set `[server]`, copy the image into the media store, or accept the new screenshot with `-u`. An unchanged screenshot needs no image: its hash matches.

## Updating

| Run | New Snapshot | Mismatch |
|---|---|---|
| `hunt run` | written | fails |
| `hunt run -u` | written | replaced |
| `hunt run --ci` | fails | fails |

After a full, passing run (no `--tags`, Feature or `--scenarios-from`), Snapshots no Scenario used are reported as obsolete; `-u` removes them. The run ends with a line like `Snapshots: 5 matched, 1 written`.

The Run Overview image and the hosted media store are in [hosted.md](hosted.md).
