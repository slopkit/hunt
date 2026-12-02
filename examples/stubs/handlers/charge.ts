// A Decoy Handler: declines charges of 10000 or more, accepts the rest.
export default {
  async fetch(request: Request, env: { decoy: { ruleId: string }; limit?: number }) {
    const amount = Number(new URLSearchParams(await request.text()).get("amount") ?? 0);
    if (amount >= (env.limit ?? 10000)) {
      return Response.json(
        { error: { type: "card_error", code: "card_declined", amount } },
        { status: 402 },
      );
    }
    return Response.json({ id: "ch_handler", status: "succeeded", amount });
  },
};
