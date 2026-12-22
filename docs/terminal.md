# Command-line programs: Tapes

Hunt tests command-line programs with **Tapes**: [VHS](https://github.com/charmbracelet/vhs) `.tape` files with three extra lines that check what a command did. VHS types the Tape into a real shell and renders the video. asciinema records that shell. Hunt then reads the recording to check the expectations. Every run leaves a recording you can replay in asciinema, the videos and a page to embed. You can put two runs side by side, with their commands lined up in time.

Decision record: [ADR 2026-12-20](adr/2026-12-20-tapes-vhs-asciinema-osc133-adr.md). Code: the `hunt-terminal` crate ([`crates/hunt-terminal`](../crates/hunt-terminal)). Example: [`examples/terminal`](../examples/terminal), test: `scripts/test-terminal.sh`.

## Needs

`vhs` (with its `ttyd`, `ffmpeg` and Chromium), `asciinema` (2.x or 3.x) and the Tape's shell (default `bash`) on `PATH`. A side-by-side video also needs `agg` and `ffmpeg`. The dev shell has all of them. To use other binaries, set `vhs`, `asciinema`, `agg` or `ffmpeg` (each a command list) under `[terminal]`.

## A Tape

```tape
Set Shell bash
Set Width 900
Set Height 400

Hide                                  # setup, squashed out of the recording
Type "export PATH=$PWD/bin:$PATH; cd $(mktemp -d); clear"
Enter
Show

Type "mycli --download"
Enter
ExpectExit 0                          # its exit status
Expect "saved out.txt"                # its output contains this text
Expect /\(\d+ bytes\)/                # or matches this regex
ExpectNot "warning"                   # or does not

Type "rm out.txt"
Enter
ExpectExit 0
```

Everything else is plain VHS: `Type`, `Enter`, `Sleep`, `Wait`, `Ctrl+C`, `Set ...`, `Env`, `Source`, `Screenshot`, `Output`.

- **A command** is what was typed before an `Enter`. Hunt follows `Type`, `Backspace`, `Space`, `Copy`/`Paste`, `Ctrl+C`, `Ctrl+U` and `Ctrl+W`. After `Tab` or an arrow key Hunt no longer knows the line, so the command is listed as "command N".
- **An expectation** checks the last command submitted before it. Output is the command's text as it ended on screen: a progress bar that redraws one line counts as its last state, and colors are dropped. `Expect` and `ExpectNot` take `"text"` or `/regex/` (Rust regex syntax).
- **Waiting.** Hunt adds a VHS `Wait@15s` before the first expectation of a command, unless the Tape already waits. The command then finishes before the next one is typed. `wait_secs` changes the timeout, and `0` turns the insert off.
- **`Output`** lines pick the formats: `.gif`, `.mp4`, `.webm`, `.txt`, `.ascii`, `frames/`, and `.cast`, the format of [VHS PR #706](https://github.com/charmbracelet/vhs/pull/706). VHS does not ship that PR yet, so Hunt writes the `.cast` file itself, at full fidelity. Hunt drops the directory part and writes everything to the run's directory, `Screenshot` files included. A Tape without a video `Output` gets the formats listed in `outputs`.
- **Shells.** Expectations work in `bash`, `zsh`, `fish` and `nu` (`Set Shell zsh`), each with its own syntax and exit statuses. The other shells VHS knows (`osh`, `xonsh`, `pwsh`) record and render, but `hunt tape run` refuses expectations in them.

`hunt create tape cli/download` writes a starter Tape under `tapes`, and `hunt tape list` prints each Tape's commands and expectations without running anything.

## Running

```console
$ hunt tape run                       # every Tape under [terminal] tapes
$ hunt tape run tapes/download.tape
✗ tapes/download.tape  (5.2 s)
    ✓ $ mycli --download  (exit 0, 0.5 s)
        ✓ ExpectExit 0
        ✓ Expect "saved out.txt"
    ✗ $ cat out.txt  (exit 0, 0.0 s)
        ✗ Expect "hello from mycli"
          │ output was:
          │ hi from mycli 2
          jump: .hunt/runs/e492…/tapes/download/index.html#t=1.27
    Recording: .hunt/runs/e492…/tapes/download/download.cast  (asciinema play)
    Output:    .hunt/runs/e492…/tapes/download/download.mp4
    Player:    .hunt/runs/e492…/tapes/download/index.html
```

`hunt tape run` exits 1 when an expectation fails, the Tape submits more or fewer commands than the recording holds, or VHS fails (a `Wait` timed out, for example). `--json` prints one result per Tape.

Each run writes `<artifacts>/<run>/tapes/<tape>/`:

| File | What it is |
|---|---|
| `<tape>.cast` | The recording (asciicast v2): real colors and cursor moves, a marker per command, hidden setup squashed to no time. `asciinema play <tape>.cast` replays it. |
| `<tape>.mp4` etc. | What VHS rendered. |
| `index.html` | The recording in asciinema-player, with the commands, their exit statuses, output and expectations. Click a row to jump to it, or open `index.html#t=12.5`. It loads asciinema-player from jsDelivr and SlopKit UI from ui.slopkit.dev, so it needs the network to look right. `hunt upload` sends the run's Tapes and Recordings to the Hosted Service, which shows them on the run's page and compares each Recording with main's. |
| `result.json` | The result `--json` prints. |
| `tape.vhs.tape` | The script VHS ran. |

**Embedding.** The page's "Embed" box has ready snippets: Markdown `![download](download.mp4)` (GitLab renders an MP4 or GIF inline), an HTML `<video>`, and an asciinema-player snippet for the `.cast`.

## From Steps

A Scenario can play a Tape and use what it found:

```ts
When("I play the tape {string}", async (ctx, path: string) => {
  ctx.state.tape = await ctx.terminal.tape(path);  // throws if an expectation failed
});
```

The result has `commands` (each with `command`, `exit`, `output`, `duration`), `expectations`, `cast`, `outputs` and `page`. `{ check: false }` returns a failed run instead of throwing. Recordings go to `<artifacts>/<run>/<scenario>/tapes/`.

## Comparing two recordings

```console
$ hunt tape compare <before> <after> [--video] [--labels "v1" "v2"] [--check] [--out DIR]
```

`<before>` and `<after>` are `.cast` files, run directories, or `RUN/TAPE` (a run id and a Tape name in the artifacts directory, such as `1e6f…/download`). Any asciicast with OSC 133 command marks works, Hunt's or not. No `hunt.toml` is needed.

The command pairs the two recordings' commands by their text, as a longest common subsequence, so a command only one side ran doesn't shift the rest. It then re-times both recordings onto one timeline. Every paired command starts at the same moment on both sides, and ends at the same moment too. Where one side was quicker, it holds its last frame until the other catches up. Say `mycli --download` takes 4 s before and 0.5 s after. The `rm out.txt` that follows still starts at the same instant in both.

It writes:

- `index.html`: both recordings side by side, playing in step, with one scrubber. Ticks mark each command and red ticks mark differences. **◀ difference / difference ▶** (keys `p` / `n`) stop both sides just after the next place where their output diverges: the first character that differs, at the moment both sides show it. A command with a different exit status stops at its end. The table lists every command with both exit statuses and durations, plus a line diff of the outputs. `index.html#diff` opens at the first difference.
- `before.cast`, `after.cast`: the re-timed recordings, the same length, with markers. In asciinema-player `[` and `]` jump between markers.
- `side-by-side.mp4` with `--video`: agg renders both re-timed recordings at one size, and ffmpeg puts them next to each other.
- `comparison.json`: the rows.

`--check` exits 1 when the recordings differ. Durations alone never count as a difference.

## `[terminal]` in hunt.toml

```toml
[terminal]
tapes = "tapes"          # directory (or file) of *.tape
outputs = ["mp4"]        # video formats when a Tape has no Output of its own
workdir = "."            # where the shell starts, relative to hunt.toml (default: the Tape's directory)
wait_secs = 15           # timeout of the inserted Wait; 0 inserts none
timeout_secs = 600       # longest a whole Tape may run
# vhs = ["vhs"]   asciinema = ["asciinema"]   agg = ["agg"]   ffmpeg = ["ffmpeg"]
```

`hunt tape` needs no Step Host: a project that only has Tapes can leave out `features`, `steps` and `runtime`.

## How the recording works

VHS starts its shell by name from `PATH`. For a Tape run, Hunt puts a directory at the front of `PATH` holding a link named `bash` that points at the `hunt` binary. Started under that name, `hunt` execs `asciinema rec` on the real bash. It passes along VHS's prompt and, for bash, adds two shell variables:

- `PS0='\e]133;C\a'`: printed when a command starts running.
- `PROMPT_COMMAND` prints `\e]133;D;<exit status>\a` when it finished.

zsh gets the same marks from `preexec` and `precmd` hooks in a `.zshrc` of Hunt's own, fish from `fish_preexec` and `fish_postexec` handlers, and nushell prints them itself (`shell_integration.osc133`).

These are the OSC 133 "semantic prompt" marks terminals use for shell integration. xterm.js in VHS, asciinema-player and agg ignore them, so videos and playback look the same. Hunt reads the commands, their output and their exit statuses from the marks in the recording. The session's `PATH` is the original one, so commands never see the link. asciinema gets an empty config directory, so the user's settings, such as an idle time limit, don't apply. Its session command, which spells out `PATH`, is left out of the saved `.cast` header.
