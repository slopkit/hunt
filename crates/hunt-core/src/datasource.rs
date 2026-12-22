//! Data Sources: read-only access to a product's database from Steps:
//! Postgres (here), and MySQL or MariaDB (`mysql.rs`).
//!
//! Database access works on any Environment, so it must not be able to change
//! anything. It is enforced three ways (see the Snapshots ADR):
//!
//! 1. **Read-only transactions.** Every query runs inside `BEGIN READ ONLY`,
//!    after a snapshot is taken (so a query cannot switch the transaction to
//!    read-write), and is always rolled back. The session also defaults to
//!    read-only.
//! 2. **No write privileges.** Hunt refuses to use a connection whose role
//!    can write: a superuser, a member of `pg_write_all_data`, or a role with
//!    INSERT, UPDATE, DELETE or TRUNCATE on any table, UPDATE on a sequence,
//!    or CREATE on a schema or the database.
//! 3. **Queries only.** The API offers `query(sql, params)` and nothing else.
//!    Only a single `SELECT`, `WITH`, `VALUES` or `TABLE` statement is
//!    accepted, and it is run as `SELECT row_to_json(t) FROM (<sql>) t`, so
//!    it cannot be anything but a query.
//!
//! MySQL has no equivalent of the last wrapper that keeps a query's order, so
//! there the server is asked first whether the statement is a query.
//!
//! Each layer refuses writes by itself; the tests check them one by one.

mod mysql;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_postgres::types::{Format, IsNull, ToSql, Type, to_sql_checked};
use tokio_postgres::{Client, Config as PgConfig};

use crate::protocol::RpcError;

pub use mysql::MysqlSource;

/// `[data_sources.<name>]` in `hunt.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataSourceConfig {
    /// Which database this is. Default: what the URL's scheme says.
    pub kind: Option<Kind>,
    /// Connection URL: `postgres://user:password@host/db?sslmode=require` or
    /// `mysql://user:password@host/db`.
    /// Prefer `url_env`, so the password stays out of the repository.
    pub url: Option<String>,
    /// Name of the environment variable that holds the URL.
    pub url_env: Option<String>,
    /// A PEM file of extra CA certificates to trust for TLS.
    pub tls_ca_file: Option<std::path::PathBuf>,
    /// Longest a query may run.
    #[serde(default = "default_timeout")]
    pub statement_timeout_secs: u64,
    /// A query returning more rows than this fails.
    #[serde(default = "default_max_rows")]
    pub max_rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Postgres,
    #[serde(alias = "mariadb")]
    Mysql,
}

fn default_timeout() -> u64 {
    10
}
fn default_max_rows() -> usize {
    1000
}

impl DataSourceConfig {
    fn kind(&self, url: &str) -> Kind {
        let mysql = ["mysql://", "mariadb://"]
            .iter()
            .any(|s| url.starts_with(s));
        self.kind
            .unwrap_or(if mysql { Kind::Mysql } else { Kind::Postgres })
    }

    pub fn resolve_url(&self, name: &str) -> Result<String> {
        match (&self.url, &self.url_env) {
            (Some(_), Some(_)) => bail!("data source {name}: set `url` or `url_env`, not both"),
            (Some(url), None) => Ok(url.clone()),
            (None, Some(var)) => std::env::var(var).with_context(|| {
                format!("data source {name}: environment variable {var} is not set")
            }),
            (None, None) => bail!("data source {name}: set `url` or `url_env`"),
        }
    }
}

/// A parameter sent in Postgres' text format, so the server parses it as
/// whatever type the query expects.
#[derive(Debug)]
struct TextParam(Option<String>);

impl ToSql for TextParam {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match &self.0 {
            Some(text) => {
                out.extend_from_slice(text.as_bytes());
                Ok(IsNull::No)
            }
            None => Ok(IsNull::Yes),
        }
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    fn encode_format(&self, _ty: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

fn text_param(v: &Value) -> TextParam {
    TextParam(match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    })
}

/// What the role may do that a read-only Data Source must not allow.
const WRITE_PRIVILEGES: &str = r#"
select what from (
select 'superuser' as what from pg_roles where rolname = current_user and rolsuper
union all
select 'member of ' || g.rolname from pg_roles g
  where g.rolname in ('pg_write_all_data', 'pg_write_server_files', 'pg_execute_server_program')
    and pg_has_role(current_user, g.oid, 'member')
union all
select case c.relkind when 'S' then 'UPDATE on sequence ' else 'INSERT, UPDATE, DELETE or TRUNCATE on ' end
       || quote_ident(n.nspname) || '.' || quote_ident(c.relname)
  from pg_class c join pg_namespace n on n.oid = c.relnamespace
  where n.nspname not in ('pg_catalog', 'information_schema') and n.nspname !~ '^pg_(toast|temp)'
    and ((c.relkind in ('r', 'p', 'v', 'm', 'f') and (
            has_any_column_privilege(current_user, c.oid, 'INSERT')
         or has_any_column_privilege(current_user, c.oid, 'UPDATE')
         or has_table_privilege(current_user, c.oid, 'DELETE')
         or has_table_privilege(current_user, c.oid, 'TRUNCATE')))
      or (c.relkind = 'S' and has_sequence_privilege(current_user, c.oid, 'UPDATE')))
union all
select 'CREATE in schema ' || quote_ident(nspname) from pg_namespace
  where nspname !~ '^pg_' and nspname <> 'information_schema'
    and has_schema_privilege(current_user, oid, 'CREATE')
union all
select 'CREATE in database ' || quote_ident(current_database())
  where has_database_privilege(current_user, current_database(), 'CREATE')
) q order by (what <> 'superuser'), what
"#;

/// Which of the three layers a connection applies. Everything on in normal
/// use; tests turn layers off to see that each of the others holds alone.
#[derive(Debug, Clone, Copy)]
pub struct Layers {
    pub role_check: bool,
    pub read_only_transaction: bool,
    pub queries_only: bool,
}

impl Layers {
    pub const ALL: Layers = Layers {
        role_check: true,
        read_only_transaction: true,
        queries_only: true,
    };
}

pub struct PostgresSource {
    name: String,
    config: DataSourceConfig,
    url: String,
    layers: Layers,
    /// The connection, made on first use. Queries take turns on it, because
    /// each one is a BEGIN ... ROLLBACK sequence.
    client: Mutex<Option<Client>>,
}

impl PostgresSource {
    pub fn new(name: &str, config: DataSourceConfig) -> Result<Self> {
        Self::with_layers(name, config, Layers::ALL)
    }

    /// For tests of a single layer. Not reachable from `hunt.toml`.
    pub fn with_layers(name: &str, config: DataSourceConfig, layers: Layers) -> Result<Self> {
        let url = config.resolve_url(name)?;
        url.parse::<PgConfig>()
            .with_context(|| format!("data source {name}: invalid connection URL"))?;
        Ok(Self {
            name: name.to_string(),
            config,
            url,
            layers,
            client: Mutex::new(None),
        })
    }

    async fn connect(&self) -> Result<Client> {
        let mut pg: PgConfig = self.url.parse()?;
        let timeout = self.config.statement_timeout_secs * 1000;
        let read_only = if self.layers.read_only_transaction {
            "-c default_transaction_read_only=on "
        } else {
            ""
        };
        let options = format!(
            "{read_only}-c statement_timeout={timeout} -c idle_in_transaction_session_timeout=60000"
        );
        pg.options(&options);
        pg.application_name("hunt");
        pg.connect_timeout(Duration::from_secs(10));

        // The operating system's trust store, plus `tls_ca_file`.
        let mut extra = Vec::new();
        if let Some(file) = &self.config.tls_ca_file {
            use rustls::pki_types::{CertificateDer, pem::PemObject};
            for cert in CertificateDer::pem_file_iter(file)
                .with_context(|| format!("cannot read {}", file.display()))?
            {
                extra.push(cert.with_context(|| format!("bad certificate in {}", file.display()))?);
            }
        }
        let tls = tokio_postgres_rustls::MakeRustlsConnect::new(crate::tls::client_config(extra)?);
        let (client, connection) = pg
            .connect(tls)
            .await
            .with_context(|| format!("data source {}: cannot connect", self.name))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });

        if self.layers.role_check {
            let rows = client.query(WRITE_PRIVILEGES, &[]).await?;
            if !rows.is_empty() {
                let what = rows.iter().map(|r| r.get::<_, String>(0)).collect();
                let user: String = client
                    .query_one("select current_user::text", &[])
                    .await?
                    .get(0);
                bail!(refusal(&self.name, &user, what));
            }
        }
        Ok(client)
    }

    /// Checks the connection and the role, for `hunt db check`.
    pub async fn check(&self) -> Result<()> {
        let mut guard = self.client.lock().await;
        if guard.is_none() {
            *guard = Some(self.connect().await?);
        }
        Ok(())
    }

    /// Runs one query and returns its rows as JSON objects.
    pub async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        let sql = if self.layers.queries_only {
            queries_only(sql)?
        } else {
            sql.trim().trim_end_matches(';').to_string()
        };
        let wrapped = if self.layers.queries_only {
            format!(
                "select row_to_json(t)::text from (\n{sql}\n) t limit {}",
                self.config.max_rows + 1
            )
        } else {
            sql
        };

        let mut guard = self.client.lock().await;
        if guard.as_ref().is_none_or(Client::is_closed) {
            *guard = Some(self.connect().await?);
        }
        let client = guard.as_ref().expect("connected");

        if self.layers.read_only_transaction {
            client.batch_execute("begin read only").await?;
            // Take the transaction's snapshot now: after it, a query cannot
            // switch the transaction to read-write.
            client.batch_execute("select 1").await?;
        }
        let result = async {
            let statement = client.prepare(&wrapped).await?;
            if statement.params().len() != params.len() {
                bail!(
                    "the query takes {} parameters, {} given",
                    statement.params().len(),
                    params.len()
                );
            }
            let texts: Vec<TextParam> = params.iter().map(text_param).collect();
            let refs: Vec<&(dyn ToSql + Sync)> =
                texts.iter().map(|t| t as &(dyn ToSql + Sync)).collect();
            if !self.layers.queries_only {
                // Only reachable from tests that turn the layer off.
                let n = client.execute(&statement, &refs).await?;
                return Ok(vec![json!({ "rows_affected": n })]);
            }
            let rows = client.query(&statement, &refs).await?;
            if rows.len() > self.config.max_rows {
                bail!(too_many_rows(self.config.max_rows));
            }
            rows.iter()
                .map(|r| {
                    let text: String = r.try_get(0)?;
                    Ok(serde_json::from_str(&text)?)
                })
                .collect::<Result<Vec<Value>>>()
        }
        .await;
        if self.layers.read_only_transaction {
            // Always roll back: nothing a query did is kept.
            if client.batch_execute("rollback").await.is_err() {
                *guard = None;
            }
        }
        result.map_err(|e| {
            match e
                .downcast_ref::<tokio_postgres::Error>()
                .and_then(|e| e.as_db_error())
            {
                Some(db) => anyhow!("{}: {}", db.severity(), db.message()),
                None => e,
            }
        })
    }
}

/// Why a connection that can write is not used.
fn refusal(source: &str, role: &str, mut what: Vec<String>) -> String {
    let more = what.len().saturating_sub(8);
    what.truncate(8);
    format!(
        "data source {source}: refusing to use role {role:?}, which can write: {}{}. \
         Connect with a role that only has SELECT.",
        what.join("; "),
        if more > 0 {
            format!("; and {more} more")
        } else {
            String::new()
        }
    )
}

fn too_many_rows(max: usize) -> String {
    format!("the query returns more than {max} rows (max_rows); narrow it with WHERE or LIMIT")
}

/// The only statements a Data Source runs: one query, no more.
fn queries_only(sql: &str) -> Result<String> {
    let trimmed = sql.trim().trim_end_matches(';').trim_end();
    let mut rest = trimmed;
    // Skip leading comments and whitespace to see the first word.
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, r)| r);
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '(')
        .collect::<String>()
        .to_ascii_lowercase();
    if !(word.starts_with('(') || ["select", "with", "values", "table"].contains(&word.as_str())) {
        bail!(
            "a Data Source takes queries only (SELECT, WITH, VALUES or TABLE), not: {}",
            trimmed
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(60)
                .collect::<String>()
        );
    }
    Ok(trimmed.to_string())
}

/// One configured database.
pub enum DataSource {
    Postgres(PostgresSource),
    Mysql(MysqlSource),
}

impl DataSource {
    pub fn new(name: &str, config: DataSourceConfig) -> Result<Self> {
        Self::with_layers(name, config, Layers::ALL)
    }

    /// For tests of a single layer. Not reachable from `hunt.toml`.
    pub fn with_layers(name: &str, config: DataSourceConfig, layers: Layers) -> Result<Self> {
        let url = config.resolve_url(name)?;
        Ok(match config.kind(&url) {
            Kind::Postgres => Self::Postgres(PostgresSource::with_layers(name, config, layers)?),
            Kind::Mysql => Self::Mysql(MysqlSource::new(name, config, &url, layers)?),
        })
    }

    /// Checks the connection and the role, for `hunt db`.
    pub async fn check(&self) -> Result<()> {
        match self {
            Self::Postgres(s) => s.check().await,
            Self::Mysql(s) => s.check().await,
        }
    }

    /// Runs one query and returns its rows as JSON objects.
    pub async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        match self {
            Self::Postgres(s) => s.query(sql, params).await,
            Self::Mysql(s) => s.query(sql, params).await,
        }
    }
}

/// The Data Sources of a project, by name.
#[derive(Default)]
pub struct DataSources {
    sources: BTreeMap<String, Arc<DataSource>>,
}

impl DataSources {
    pub fn new(configs: &BTreeMap<String, DataSourceConfig>) -> Result<Self> {
        let mut sources = BTreeMap::new();
        for (name, config) in configs {
            // The URL may come from the environment of a run that does not
            // need it, so a missing variable is only an error when used.
            match DataSource::new(name, config.clone()) {
                Ok(s) => {
                    sources.insert(name.clone(), Arc::new(s));
                }
                Err(e) if config.url.is_none() => {
                    eprintln!("hunt: {e:#} (the data source is unavailable)");
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Self { sources })
    }

    pub fn names(&self) -> Vec<String> {
        self.sources.keys().cloned().collect()
    }

    /// The named source, or the only one when `name` is `None`.
    pub fn get(&self, name: Option<&str>) -> Result<&Arc<DataSource>, RpcError> {
        let fail = |message: String| RpcError {
            code: RpcError::INVALID_PARAMS,
            message,
            data: None,
        };
        match name {
            Some(n) => self.sources.get(n).ok_or_else(|| {
                fail(format!(
                    "no data source {n:?}; configured: {:?}",
                    self.names()
                ))
            }),
            None if self.sources.len() == 1 => Ok(self.sources.values().next().expect("one")),
            None if self.sources.is_empty() => Err(fail(
                "no data source: add [data_sources.<name>] to hunt.toml".into(),
            )),
            None => Err(fail(format!(
                "several data sources, name one with ctx.db.source(name): {:?}",
                self.names()
            ))),
        }
    }

    pub async fn handle(&self, params: Value) -> Result<Value, RpcError> {
        let name = params.get("source").and_then(Value::as_str);
        let source = self.get(name)?;
        let sql = params
            .get("sql")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError {
                code: RpcError::INVALID_PARAMS,
                message: "db.query needs `sql`".into(),
                data: None,
            })?;
        let args = params
            .get("params")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let rows = source.query(sql, &args).await.map_err(|e| RpcError {
            code: RpcError::INTERNAL,
            message: format!("{e:#}"),
            data: None,
        })?;
        Ok(json!({ "rows": rows }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_queries() {
        for ok in [
            "select 1",
            "  SELECT 1;",
            "with a as (select 1) select * from a",
            "values (1)",
            "table users",
            "(select 1) union (select 2)",
            "-- hi\nselect 1",
            "/* x */ select 1",
        ] {
            assert!(queries_only(ok).is_ok(), "{ok}");
        }
        for bad in [
            "insert into t values (1)",
            "update t set a = 1",
            "delete from t",
            "drop table t",
            "truncate t",
            "create table t()",
            "commit",
            "set transaction read write",
            "begin",
            "call p()",
            "explain select 1",
            "copy t from stdin",
        ] {
            assert!(queries_only(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_params() {
        assert!(text_param(&Value::Null).0.is_none());
        assert_eq!(text_param(&json!(5)).0.as_deref(), Some("5"));
        assert_eq!(text_param(&json!("x")).0.as_deref(), Some("x"));
        assert_eq!(text_param(&json!({"a": 1})).0.as_deref(), Some("{\"a\":1}"));
    }

    #[test]
    fn needs_a_url() {
        let c: DataSourceConfig = toml::from_str("kind = \"postgres\"").unwrap();
        assert!(c.resolve_url("x").is_err());
        let c: DataSourceConfig =
            toml::from_str("url = \"postgres://u@h/d\"\nurl_env = \"X\"").unwrap();
        assert!(c.resolve_url("x").is_err());
    }
}
