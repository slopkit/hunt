/**
 * Data Sources: read-only SQL for Steps, `ctx.db.query(sql, params)`.
 *
 * Hunt's core runs the query, never the Step Host, so the guarantees hold
 * whatever a Step does: every query runs in a read-only transaction, Hunt
 * refuses a connection whose role can write, and the only operation is a
 * query (one SELECT, WITH, VALUES or TABLE statement). Configure Data
 * Sources in hunt.toml as `[data_sources.<name>]`.
 */

export type Row = Record<string, unknown>;

export interface DataSource {
  /**
   * Runs one query and returns its rows as objects. `params` fill `$1`, `$2`...
   * (`?` on MySQL) and are sent as text, so the server converts them to the type the query
   * expects (`where id = $1` with `42` or `"42"`). Objects and arrays are sent
   * as JSON text.
   */
  query<T extends Row = Row>(sql: string, params?: unknown[]): Promise<T[]>;
}

export interface Db extends DataSource {
  /** A named Data Source, when hunt.toml configures more than one. */
  source(name: string): DataSource;
}

type Call = (method: string, params: unknown) => Promise<any>;

export function makeDb(call: Call): Db {
  const on = (source?: string): DataSource => ({
    async query<T extends Row = Row>(sql: string, params: unknown[] = []) {
      const r = await call("db.query", { source, sql, params });
      return r.rows as T[];
    },
  });
  return { ...on(), source: (name) => on(name) };
}
