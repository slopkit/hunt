# Explorations

An Exploration runs Steps once, with a one-off setup, against the product's own Step definitions. It needs no `.feature` file and never changes the Baseline.

```console
$ hunt explore 'Given an Account "Grace"' 'When I add 40 and 2' 'Then the sum is 42'
Exploration (nothing is recorded in the Baseline)
✓ Exploration › Exploration  (7 ms)
    ✓ Given an Account "Grace"
        → { "id": 1, "name": "Grace" }
    ✓ When I add 40 and 2
        → 42
    ✓ Then the sum is 42
```

- **Steps** are arguments, one per argument, or lines on stdin when there are none (or the argument is `-`). A line without a keyword is a Step too. Tables and doc strings follow their Step, as in a `.feature` file.
- **Results** print as in a run, plus what each Step returned (`→`), so an agent can look at the state of the product Step by Step. `--json` prints the outcome as JSON, with the return values.
- **Services** are the ones a Scenario gets: `ctx.browser`, `ctx.stub`, `ctx.clock`, `ctx.fetch`, the data Snapshots. Everything the Exploration set up (Stubs, Clock Shifts, browser) is torn down when it ends, as for a Scenario. State does not carry from one `hunt explore` to the next.
- **Hooks** run, and `ctx.scenario.tags` contains `exploration`, so a Before hook can tell.
- **Snapshots** are never written. One the Baseline does not have is "unrecorded", not a failure; inline Snapshots are not written into the Step file. (An Exploration's Feature has no `.snap` file, so it compares against nothing.) Screens are listed after the Steps, with their screenshots in the run's artifacts directory, and are not added to the Experience Map.
- **Exit code** is 0 when every Step passed, 1 otherwise, 2 for bad input.
- **Promote** an Exploration with `--save features/upgrade.feature --name "Upgrade after the Trial"`: the Steps are written as a new Scenario in a new file. `--save` refuses to overwrite a file.

`scripts/test-explore.sh` runs `examples/explore` on every runtime on PATH.
