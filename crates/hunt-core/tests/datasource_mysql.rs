//! Each layer of the read-only Data Source against a real MySQL or MariaDB,
//! alone. The Postgres twin is `datasource_pg.rs`.
//!
//! Needs a database set up with `examples/datasource/setup-mysql.sql`; run by
//! `scripts/test-datasource-mysql.sh`, which starts one and sets
//! `HUNT_TEST_MYSQL` to `host:port/database`. Run with `--test-threads=1`.

use hunt_core::datasource::{DataSource, DataSourceConfig, Layers};
use serde_json::{Value, json};

fn at() -> String {
    std::env::var("HUNT_TEST_MYSQL")
        .expect("HUNT_TEST_MYSQL=host:port/database (see scripts/test-datasource-mysql.sh)")
}

fn source(role: &str, layers: Layers) -> DataSource {
    let url = format!("mysql://{role}:pw@{}?sslmode=disable", at());
    let config: DataSourceConfig = toml::from_str(&format!("url = {url:?}")).unwrap();
    DataSource::with_layers(role, config, layers).unwrap()
}

fn maria() -> bool {
    std::env::var("HUNT_TEST_MARIADB").is_ok()
}

const NONE: Layers = Layers {
    role_check: false,
    read_only_transaction: false,
    queries_only: false,
};

async fn users() -> Value {
    source("hunt_ro", Layers::ALL)
        .query(
            "select count(*) as n, group_concat(plan order by id) as plans from users",
            &[],
        )
        .await
        .unwrap()[0]
        .clone()
}

fn is_err(r: anyhow::Result<Vec<Value>>, needle: &str) {
    let e = format!(
        "{:#}",
        r.expect_err("the statement should have been refused")
    );
    assert!(e.contains(needle), "wanted {needle:?}, got {e}");
}

const WRITES: [&str; 6] = [
    "insert into users (name) values ('Mallory')",
    "update users set plan = 'free'",
    "delete from users",
    "truncate users",
    "create table t (a int)",
    "with a as (select 1) delete from users",
];

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn without_any_layer_a_writing_role_writes() {
    let src = source("hunt_rw", NONE);
    let before = users().await;
    let r = src
        .query("insert into users (name) values ('Control')", &[])
        .await
        .unwrap();
    assert_eq!(r[0]["rows_affected"], 1);
    assert_ne!(users().await, before);
    src.query("delete from users where name = 'Control'", &[])
        .await
        .unwrap();
    assert_eq!(users().await, before);
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn layer_1_read_only_transactions_alone_refuse_writes() {
    let src = source(
        "hunt_rw",
        Layers {
            read_only_transaction: true,
            ..NONE
        },
    );
    let before = users().await;
    for sql in WRITES
        .iter()
        .filter(|s| !(maria() && s.starts_with("with")))
    {
        is_err(src.query(sql, &[]).await, "READ ONLY transaction");
    }
    // A stored function that writes, called from a query.
    is_err(
        src.query("select add_user('Mallory')", &[]).await,
        "READ ONLY transaction",
    );
    // Ending the transaction or changing the session does not help the next call.
    src.query("commit", &[]).await.ok();
    src.query("set session transaction read write", &[])
        .await
        .ok();
    is_err(
        src.query("delete from users", &[]).await,
        "READ ONLY transaction",
    );
    assert_eq!(users().await, before);
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn layer_2_refuses_roles_that_can_write() {
    let only_role = Layers {
        role_check: true,
        ..NONE
    };
    for (role, why) in [
        ("hunt_rw", "INSERT on `hunt_test`.`users`"),
        ("hunt_col", "UPDATE on `hunt_test`.`users`"),
        ("hunt_exec", "EXECUTE on `hunt_test`.*"),
        ("hunt_role", "DELETE on `hunt_test`.`users`"),
        ("hunt_nested", "DELETE on `hunt_test`.`users`"),
        ("hunt_super", "on *.*"),
    ] {
        let e = format!(
            "{:#}",
            source(role, only_role).check().await.expect_err(role)
        );
        assert!(
            e.contains("refusing to use role") && e.contains(why),
            "{role}: {e}"
        );
    }
    is_err(
        source("hunt_rw", Layers::ALL).query("select 1", &[]).await,
        "refusing to use role",
    );
    // SELECT only is fine, also when it comes from a role.
    source("hunt_ro", only_role).check().await.unwrap();
    source("hunt_reader", only_role).check().await.unwrap();
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn layer_3_only_queries_alone_refuse_statements() {
    let src = source(
        "hunt_rw",
        Layers {
            queries_only: true,
            ..NONE
        },
    );
    let before = users().await;
    for sql in WRITES.iter().take(5).chain(&[
        "commit",
        "set session transaction read write",
        "call p()",
        "handler users open",
    ]) {
        is_err(src.query(sql, &[]).await, "takes queries only");
    }
    for sql in [
        WRITES[5],
        "with a as (select 1 as x) update users set plan = 'free'",
        "select 1; delete from users",
        "select 1) or exists (select 2",
        "select name into @x from users limit 1",
        "select name from users into outfile '/tmp/hunt-outfile'",
    ] {
        is_err(src.query(sql, &[]).await, "ERROR ");
    }
    assert_eq!(users().await, before);
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn all_layers_read_rows() {
    let src = source("hunt_ro", Layers::ALL);
    let rows = src
        .query("select id, name, active from users where plan = ? and id > ? and active = ? order by id desc limit ?", &[
            json!("paid"),
            json!("1"),
            json!(true),
            json!(1),
        ])
        .await
        .unwrap();
    assert_eq!(rows, vec![json!({ "id": 3, "name": "Linus", "active": 1 })]);
    is_err(
        src.query("select ?", &[]).await,
        "takes 1 parameters, 0 given",
    );
    let rows = src
        .query("select ? is null as missing", &[Value::Null])
        .await
        .unwrap();
    assert_eq!(rows[0], json!({ "missing": 1 }));
    // The outer ORDER BY is kept, duplicate names and comments are fine.
    let rows = src
        .query(
            "select name, name from users order by name desc -- all",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["Linus", "Grace", "Ada"]
    );

    let row = src.query("select * from kinds", &[]).await.unwrap()[0].clone();
    // MariaDB keeps JSON as text.
    let doc = if maria() {
        json!("{\"seats\": 3}")
    } else {
        json!({ "seats": 3 })
    };
    assert_eq!(
        row,
        json!({
            "big": 18446744073709551615u64, "price": 12.5, "ratio": 0.1, "exact": 0.25, "day": "2030-01-02",
            "moment": "2030-01-02T03:04:05.25", "stamp": "2030-01-02T03:04:05+00:00", "span": "-26:30:00",
            "doc": doc, "raw": "\\x00ff", "bits": 5, "word": "żółw", "nothing": null
        })
    );
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn too_many_rows_and_too_long() {
    let make = |extra: &str| {
        let url = format!("mysql://hunt_ro:pw@{}?sslmode=disable", at());
        DataSource::new(
            "few",
            toml::from_str(&format!("url = {url:?}\n{extra}")).unwrap(),
        )
        .unwrap()
    };
    let src = make("max_rows = 2");
    is_err(
        src.query("select id from users", &[]).await,
        "more than 2 rows",
    );
    assert_eq!(
        src.query("select id from users limit 2", &[])
            .await
            .unwrap()
            .len(),
        2
    );
    let src = make("statement_timeout_secs = 1");
    let started = std::time::Instant::now();
    let _ = src
        .query(
            "select count(*) from users a, users b where sleep(3) = 0",
            &[],
        )
        .await;
    assert!(
        started.elapsed().as_secs() < 5,
        "the server stops a long query"
    );
    assert_eq!(
        src.query("select 1 as one", &[]).await.unwrap(),
        vec![json!({ "one": 1 })]
    );
}

#[tokio::test]
#[ignore = "needs MySQL: scripts/test-datasource-mysql.sh"]
async fn tls_with_a_private_ca() {
    let ca = std::env::var("HUNT_TEST_MYSQL_CA").expect("HUNT_TEST_MYSQL_CA");
    let at = at().replace("127.0.0.1", "localhost");
    let make = |extra: &str| {
        let config =
            toml::from_str(&format!("url = \"mysql://hunt_ro:pw@{at}\"\n{extra}")).unwrap();
        DataSource::new("tls", config).unwrap()
    };
    let trusted = make(&format!("tls_ca_file = {ca:?}"));
    let rows = trusted.query("select 1 as one", &[]).await.unwrap();
    assert_eq!(rows, vec![json!({ "one": 1 })]);
    // Without the CA the certificate is not trusted, and there is no fallback to plain text.
    assert!(make("").check().await.is_err());
}
