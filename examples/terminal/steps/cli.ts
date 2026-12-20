import { Then, When, type TapeRun } from "@slopkit/hunt";

When("I play the tape {string}", async (ctx, path: string) => {
  // Fails the Step when one of the Tape's expectations fails.
  ctx.state.tape = await ctx.terminal.tape(path);
});

Then("the command {string} printed {string}", (ctx, command: string, text: string) => {
  const run = ctx.state.tape as TapeRun;
  const found = run.commands.find((c) => c.command === command);
  if (!found?.output?.includes(text)) {
    throw new Error(`${command} printed ${JSON.stringify(found?.output)}; see ${run.page}`);
  }
  ctx.log(`recording: ${run.cast}`);
});
