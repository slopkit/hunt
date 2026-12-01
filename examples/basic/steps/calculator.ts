import { Given, Then, When, type Context } from "@slopkit/hunt";

interface Calc {
  result: number;
  note?: string;
}

const calc = (ctx: Context) => ctx.state as unknown as Calc;

Given("a calculator", (ctx) => {
  calc(ctx).result = 0;
});

When("I add {int} and {int}", (ctx, a: number, b: number) => {
  calc(ctx).result = a + b;
});

When("I multiply {int} by {int}", (ctx, a: number, b: number) => {
  calc(ctx).result = a * b;
});

When("I write the note:", (ctx, note: string) => {
  ctx.log(`note: ${note}`);
  calc(ctx).note = note;
});

Then("the result is {int}", (ctx, expected: number) => {
  const { result } = calc(ctx);
  if (result !== expected) throw new Error(`expected ${expected}, got ${result}`);
});

Then("the note has {int} characters", (ctx, n: number) => {
  const length = calc(ctx).note?.length ?? 0;
  if (length !== n) throw new Error(`expected ${n} characters, got ${length}`);
});
