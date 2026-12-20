# Data Sources

A Data Source is a read-only connection to a product's database. Steps read from it to check what a flow left behind (a row, a count, a status) or to take data Snapshots.

```toml
# hunt.toml
[data_sources.app]
url_env = "APP_DATABASE_URL"        # or url = "postgres://hunt_ro@db.internal/app?sslmode=require"
# statement_timeout_secs = 10       # longest a query may run
# max_rows = 1000                   # a query returning more fails
# tls_ca_file = "db-ca.pem"         # extra CA certificates to trust
```

```ts
Then("the Account is on the paid plan", async (ctx) => {
  const [row] = await ctx.db.query("select plan from accounts where email = $1", [ctx.state.email]);
  assert.equal(row.plan, "paid");
  await ctx.expect(await ctx.db.query("select id, plan from accounts order by id")).toMatchSnapshot();
});
// With several Data Sources: ctx.db.source("billing").query(...)
```

`ctx.db.query(sql, params?)` returns the rows as objects (Postgres encodes them as JSON: numbers, strings, booleans, `null`, nested JSON; timestamps are ISO strings). Parameters fill `$1`, `$2`... and are sent as text, so the server converts them to whatever type the query expects; write `$1::text::numeric` style casts only when the type cannot be inferred. `hunt db [name]` connects and checks the role without running Scenarios.

The core runs the query, not the Step Host, so none of this depends on what a Step does. Postgres only for now. TLS is verified against the operating system's trust store plus `tls_ca_file`; use `sslmode=disable` in the URL for a local database without TLS.

## Read-only, three ways

Database access works on any Environment, so it must not be able to change anything (see the [Snapshots ADR](adr/2026-12-01-jest-style-snapshots-adr.md)). Each layer refuses writes on its own; `scripts/test-datasource.sh` checks them one by one against a real Postgres.

1. **Read-only transactions.** Every query runs in `BEGIN READ ONLY` after a snapshot is taken, so it cannot switch the transaction to read-write (`set_config('transaction_read_only', ...)`, `SET TRANSACTION READ WRITE` fail), and is always rolled back. The session also defaults to read-only. Postgres answers `cannot execute INSERT in a read-only transaction`.
2. **A role without write privileges.** On connecting, Hunt checks the role and refuses it if it is a superuser, a member of `pg_write_all_data`, `pg_write_server_files` or `pg_execute_server_program`, has INSERT, UPDATE, DELETE or TRUNCATE (also on a single column) on any table or view, UPDATE on a sequence, or CREATE on a schema or the database. The error lists what the role can do. Create a role with `GRANT SELECT` only (`examples/datasource/setup.sql`). Hunt cannot see what functions a role may run: a `SECURITY DEFINER` function that writes is still stopped by layer 1.
3. **Queries only.** The API has one operation, `query`. The SQL must be one `SELECT`, `WITH`, `VALUES` or `TABLE` statement; `INSERT`, `COMMIT`, `SET`, `EXPLAIN`, `COPY` and so on are refused before they reach the database. The statement is sent as the body of `select row_to_json(t) from (<sql>) t`, so a second statement cannot be added, and a data-modifying CTE is a syntax error there.

## Limits

- One connection per Data Source, shared by all workers; queries take turns.
- A Data Source in a Scenario's Environment is not shifted by a Clock Shift: Postgres' `now()` stays real.
