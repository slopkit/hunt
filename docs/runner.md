# Running Scenarios

```console
$ hunt run                        # one Step Host, Scenarios one after another
$ hunt run --workers 4            # four Step Hosts (or `workers = 4` in hunt.toml)
$ hunt run -t "@smoke and not @slow"
$ hunt run features/billing       # a directory or a Feature file
$ hunt run features/upgrade.feature:12   # the Scenario that line 12 is part of, or one Examples row
```

## Workers

Each worker owns one Step Host process, so Step files, `ctx.state` and module state are not shared between workers. Scenarios start in order; a worker takes the next one as soon as it is free. The workers share one browser adapter (each Scenario run has its own browser session), one set of Snapshots and the same Stubs service. They are safe to share: Snapshot state is kept per Scenario run and written once at the end, and Stubs and browser sessions are keyed by the Scenario run's trace id.

A Scenario tagged `@controlled` (on the Scenario, its Examples, the Rule or the Feature) holds the whole Environment, for example because it shifts the clock. It runs alone: it waits until the running Scenarios have finished, and no other Scenario starts until it is done. Scenarios queued behind it wait too, so the order is kept.

Output is one block per Scenario, printed in Scenario order whichever worker finishes first, so the output (apart from durations) is the same for any number of workers. A Step's `ctx.log` lines appear under that Step. Anything a Step writes to stderr directly is not buffered.

Two Scenarios whose Snapshot names collide are refused as before. A Step that keeps state outside Hunt (a shared database row, a fixed port) is the product's to make parallel-safe: tag it `@controlled` if it cannot be.

## Hooks

`Before` hooks run before a Scenario's first Step, `After` hooks after its last one, also when a Step failed. An `After` hook that throws fails the Scenario: the last Step is reported as failed with `After hook:` and what the hook said, or the Scenario itself when it has no Steps. When a Step had failed already, that failure stays and the hook's is printed to stderr. So an `After` hook can hold what is true of every Scenario, such as "no page wrote an error to the console".

## Cucumber Messages

```console
$ hunt run --messages run.ndjson      # normal output on stdout, messages in a file
$ hunt run --format message > run.ndjson   # messages on stdout, the human summary on stderr
```

The stream follows the [Cucumber Messages](https://github.com/cucumber/messages) protocol (version 35.0.0): `meta`, then per Feature file `source`, `gherkinDocument` and its `pickle`s, then the `stepDefinition`s the Step Host loaded, `testRunStarted`, per Scenario `testCase`, `testCaseStarted`, `testStepStarted`/`testStepFinished` and `testCaseFinished`, and `testRunFinished`. A Scenario's messages are written when it finishes, in Scenario order, so the stream does not depend on the number of workers. `testCaseStarted.workerId` says which worker ran it. Hooks (`Before`/`After`) and attachments are not part of the stream yet; tag locations carry a line but no column, because the Gherkin parser does not report them.

`examples/runner/validate-messages.mjs` checks a file against the official JSON schema, reads it with `@cucumber/query`, compares the documents and pickles with what `@cucumber/gherkin` makes of the same sources, and renders it with `@cucumber/html-formatter`. `scripts/test-runner.sh` runs it.
