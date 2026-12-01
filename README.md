# SlopKit Hunt

End-to-end testing toolkit for deployed products. Runs Gherkin Scenarios and builds an Experience Map for product and design.

Vocabulary: [CONTEXT.md](CONTEXT.md). Decisions: [docs/adr/](docs/adr/). Developed inside the [stack-hunt](https://gitlab.techtailors.net/slopkit/stack-hunt) pot stack.

## Status

Early. Implemented so far (see `PLAN.md` in the stack):

- `hunt list [--tags EXPR]`: Features, Scenarios (Backgrounds, Rules, Outlines expanded) and Steps from `.feature` files.
- `hunt steps`: the Step definitions a Step Host loads.
- `hunt run [--tags EXPR] [--json]`: runs Scenarios one at a time through a Step Host ([protocol](docs/step-host-protocol.md)).
- `@slopkit/hunt` (`packages/hunt`): `Given`/`When`/`Then`/`Step`, `Before`/`After`, Cucumber Expressions. Runs on Node and Bun.

## Try it

```console
$ devenv shell
$ test                      # cargo tests + the example suite on every runtime on PATH
$ cargo run -q --bin hunt -- -C examples/basic run
```

A product's `hunt.toml`:

```toml
features = "features"
steps = ["steps/**/*.ts"]
runtime = ["bun"]   # or ["node"], ["deno", "run", "-A"]
```
