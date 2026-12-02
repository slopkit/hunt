//! Each layer of the read-only Data Source against a real Postgres, alone.
//!
//! Needs a database set up with `examples/datasource/setup.sql`; run by
//! `scripts/test-datasource.sh`, which starts one and sets
//! `HUNT_TEST_PG` to `host:port/database`. Run with `--test-threads=1`: the
//! tests compare the data before and after.

use hunt_core::datasource::{DataSourceConfig, Layers, PostgresSource};
use serde_json::{Value, json};

fn url(role: &str) -> String {
    let at = std::env::var("HUNT_TEST_PG")
        .expect("HUNT_TEST_PG=host:port/database (see scripts/test-datasource.sh)");
    format!("postgres://{role}@{at}?sslmode=disable")
}

fn source(role: &str, layers: Layers) -> PostgresSource {
    let config: DataSourceConfig = toml::from_str(&format!("url = {:?}", url(role))).unwrap();
    PostgresSource::with_layers(role, config, layers).unwrap()
}

const NONE: Layers = Layers {
    role_check: false,
    read_only_transaction: false,
    queries_only: false,
};

async fn users(src: &PostgresSource) -> Value {
    let rows = src
        .query("select count(*)::int as n, string_agg(plan, ',' order by id) as plans from users", &[])
        .await
        .unwrap();
    rows[0].clone()
}

fn is_err(r: anyhow::Result<Vec<Value>>, needle: &str) {
    let e = format!("{:#}", r.expect_err("the statement should have been refused"));
    assert!(e.contains(needle), "wanted {needle:?}, got {e}");
}

/// Ways to write; each must fail with the reason that layer gives.
const WRITES: [&str; 6] = [
    "insert into users (name) values ('Mallory')",
    "update users set plan = 'free'",
    "delete from users",
    "truncate users",
    "create table t (a int)",
    "select nextval('users_id_seq')",
];

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn without_any_layer_a_writing_role_writes() {
    // The control: the other tests mean something because this one writes.
    let src = source("hunt_rw", NONE);
    let before = users(&PostgresSource::new("c", toml::from_str(&format!("url = {:?}", url("hunt_ro"))).unwrap()).unwrap()).await;
    let r = src.query("update users set meta = meta where id = 1", &[]).await.unwrap();
    assert_eq!(r[0]["rows_affected"], 1);
    let r = src.query("insert into users (name) values ('Control')", &[]).await.unwrap();
    assert_eq!(r[0]["rows_affected"], 1);
    src.query("delete from users where name = 'Control'", &[]).await.unwrap();
    assert_eq!(users(&source("hunt_ro", Layers::ALL)).await, before);
}

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn layer_1_read_only_transactions_alone_refuse_writes() {
    // A role that can write, no role check, no query filter: only the
    // read-only transaction stands between the SQL and the data.
    let src = source(
        "hunt_rw",
        Layers { role_check: false, read_only_transaction: true, queries_only: false },
    );
    let before = users(&source("hunt_ro", Layers::ALL)).await;
    for sql in WRITES {
        is_err(src.query(sql, &[]).await, "read-only transaction");
    }
    // Ways out of a read-only transaction.
    is_err(
        src.query("select set_config('transaction_read_only', 'off', false)", &[]).await,
        "read-write mode must be set before any query",
    );
    is_err(src.query("set transaction read write", &[]).await, "read-write mode must be set before any query");
    // Ending the transaction or changing the session default does not help the next call.
    src.query("commit", &[]).await.ok();
    src.query("set default_transaction_read_only = off", &[]).await.ok();
    src.query("set session characteristics as transaction read write", &[]).await.ok();
    is_err(src.query("insert into users (name) values ('Mallory')", &[]).await, "read-only transaction");
    is_err(src.query("delete from users", &[]).await, "read-only transaction");
    assert_eq!(users(&source("hunt_ro", Layers::ALL)).await, before);
}

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn layer_2_refuses_roles_that_can_write() {
    let only_role = Layers { role_check: true, read_only_transaction: false, queries_only: false };
    for (role, why) in [
        ("hunt_rw", "INSERT, UPDATE, DELETE or TRUNCATE on public.users"),
        ("hunt_col", "INSERT, UPDATE, DELETE or TRUNCATE on public.users"),
        ("hunt_trunc", "INSERT, UPDATE, DELETE or TRUNCATE on public.users"),
        ("hunt_seq", "UPDATE on sequence public.users_id_seq"),
        ("hunt_all", "member of pg_write_all_data"),
        ("hunt_create", "CREATE in schema public"),
        ("hunt_super", "superuser"),
    ] {
        let e = format!("{:#}", source(role, only_role).check().await.expect_err(role));
        assert!(e.contains("refusing to use role") && e.contains(why), "{role}: {e}");
    }
    // Normal use refuses them too, and never reaches a query.
    is_err(source("hunt_rw", Layers::ALL).query("select 1", &[]).await, "refusing to use role");
    // A role with SELECT only is fine.
    source("hunt_ro", only_role).check().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn layer_3_only_queries_alone_refuse_statements() {
    let src = source(
        "hunt_rw",
        Layers { role_check: false, read_only_transaction: false, queries_only: true },
    );
    let before = users(&source("hunt_ro", Layers::ALL)).await;
    for sql in WRITES.iter().take(5).chain(&["commit", "set transaction read write", "call p()", "copy users to program 'true'"]) {
        is_err(src.query(sql, &[]).await, "takes queries only");
    }
    // More than one statement, and a data-modifying CTE, cannot be smuggled into a query.
    is_err(src.query("select 1; delete from users", &[]).await, "syntax error");
    is_err(src.query("select 1) t; delete from users; select * from (select 1", &[]).await, "multiple commands");
    is_err(
        src.query("with d as (delete from users returning *) select count(*) from d", &[]).await,
        "must be at the top level",
    );
    assert_eq!(users(&source("hunt_ro", Layers::ALL)).await, before);
}

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn all_layers_read_rows_with_typed_parameters() {
    let src = source("hunt_ro", Layers::ALL);
    let rows = src
        .query(
            "select id, name, meta, active from users where plan = $1 and (meta->>'seats')::int > $2 and active = $3",
            &[json!("paid"), json!(5), json!(true)],
        )
        .await
        .unwrap();
    assert_eq!(rows, vec![json!({ "id": 3, "name": "Linus", "meta": { "seats": 10 }, "active": true })]);
    assert!(src.query("select $1::int", &[]).await.is_err());
    // Null, JSON and many rows.
    let rows = src.query("select $1::text is null as missing, $2::jsonb->>'a' as a", &[Value::Null, json!({ "a": "x" })]).await.unwrap();
    assert_eq!(rows[0], json!({ "missing": true, "a": "x" }));
    let rows = src.query("select generate_series(1, 1000) as n", &[]).await.unwrap();
    assert_eq!(rows.len(), 1000);
    is_err(src.query("select generate_series(1, 1001) as n", &[]).await, "max_rows");
}

#[tokio::test]
#[ignore = "needs Postgres: scripts/test-datasource.sh"]
async fn tls_with_a_private_ca() {
    let ca = std::env::var("HUNT_TEST_PG_CA").unwrap_or_default();
    if ca.is_empty() {
        eprintln!("skipped: no HUNT_TEST_PG_CA (openssl missing)");
        return;
    }
    let at = std::env::var("HUNT_TEST_PG").unwrap().replace("127.0.0.1", "localhost");
    let make = |extra: &str| -> PostgresSource {
        let config: DataSourceConfig =
            toml::from_str(&format!("url = \"postgres://hunt_ro@{at}?sslmode=require\"\n{extra}")).unwrap();
        PostgresSource::new("tls", config).unwrap()
    };
    let rows = make(&format!("tls_ca_file = {ca:?}"))
        .query("select ssl from pg_stat_ssl where pid = pg_backend_pid()", &[])
        .await
        .unwrap();
    assert_eq!(rows, vec![json!({ "ssl": true })]);
    // Without the CA the certificate is not trusted.
    assert!(make("").check().await.is_err());
}
