//! Read-only access to MySQL and MariaDB. The same three layers as Postgres:
//! read-only transactions, a role that cannot write, and queries only.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{Column, Conn, Opts, OptsBuilder, Params, SslOpts, Value as Cell};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{DataSourceConfig, Layers, queries_only};

/// Privileges that cannot change data. Anything else is refused: unlike
/// Postgres, MySQL names every privilege it grants, so the list can be of
/// what is allowed. EXECUTE is not here, because a stored routine may write.
const READ_PRIVILEGES: &[&str] = &[
    "USAGE",
    "SELECT",
    "SHOW VIEW",
    "SHOW DATABASES",
    "SHOW_ROUTINE",
    "SHOW CREATE ROUTINE",
    "PROCESS",
    "REPLICATION CLIENT",
    "BINLOG MONITOR",
    "SLAVE MONITOR",
];

/// The character set number of binary columns.
const BINARY: u16 = 63;

pub struct MysqlSource {
    name: String,
    config: DataSourceConfig,
    opts: Opts,
    layers: Layers,
    /// The connection, made on first use. Queries take turns on it.
    client: Mutex<Option<Conn>>,
}

impl MysqlSource {
    pub fn new(name: &str, config: DataSourceConfig, url: &str, layers: Layers) -> Result<Self> {
        let opts = options(&config, url).with_context(|| format!("data source {name}"))?;
        Ok(Self {
            name: name.to_string(),
            config,
            opts,
            layers,
            client: Mutex::new(None),
        })
    }

    async fn connect(&self) -> Result<Conn> {
        crate::tls::ensure_crypto_provider();
        let mut conn = tokio::time::timeout(Duration::from_secs(10), Conn::new(self.opts.clone()))
            .await
            .map_err(|_| anyhow!("timed out"))
            .and_then(|r| r.map_err(Into::into))
            .with_context(|| format!("data source {}: cannot connect", self.name))?;
        let version: String = conn
            .query_first("select version()")
            .await?
            .unwrap_or_default();
        let maria = version.contains("MariaDB");
        let timeout = self.config.statement_timeout_secs;
        // Timestamps are read in UTC, whatever the server's time zone.
        conn.query_drop(if maria {
            format!("set session max_statement_time = {timeout}, time_zone = '+00:00'")
        } else {
            format!(
                "set session max_execution_time = {}, time_zone = '+00:00'",
                timeout * 1000
            )
        })
        .await?;
        if self.layers.role_check {
            let what = write_privileges(&mut conn, maria).await?;
            if !what.is_empty() {
                let user: String = conn
                    .query_first("select current_user()")
                    .await?
                    .unwrap_or_default();
                bail!(super::refusal(&self.name, &user, what));
            }
        }
        if self.layers.read_only_transaction {
            conn.query_drop("set session transaction read only").await?;
        }
        Ok(conn)
    }

    pub async fn check(&self) -> Result<()> {
        let mut guard = self.client.lock().await;
        if guard.is_none() {
            *guard = Some(self.connect().await?);
        }
        Ok(())
    }

    pub async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        let sql = if self.layers.queries_only {
            queries_only(sql)?
        } else {
            sql.trim().trim_end_matches(';').to_string()
        };
        let mut guard = self.client.lock().await;
        // Taken out for the query: a query that is abandoned half-way (too
        // many rows, a timeout) must not leave its connection behind.
        let mut conn = match guard.take() {
            Some(c) => c,
            None => self.connect().await?,
        };
        let limit = Duration::from_secs(self.config.statement_timeout_secs + 5);
        let result = tokio::time::timeout(limit, self.run(&mut conn, &sql, params))
            .await
            .unwrap_or_else(|_| Err(anyhow!("the query took longer than {} s", limit.as_secs())));
        // Always roll back: nothing a query did is kept.
        let usable = !matches!(&result, Err(e) if e.is::<Abandoned>())
            && conn.query_drop("rollback").await.is_ok();
        if usable {
            *guard = Some(conn);
        }
        result.map_err(|e| match e.downcast_ref::<mysql_async::Error>() {
            Some(mysql_async::Error::Server(s)) => anyhow!("ERROR {}: {}", s.code, s.message),
            _ => e,
        })
    }

    async fn run(&self, conn: &mut Conn, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        if self.layers.read_only_transaction {
            conn.query_drop("start transaction read only").await?;
        }
        if self.layers.queries_only {
            // MySQL also takes `WITH ... DELETE` and `SELECT ... INTO`. Neither
            // can stand in a subquery, so the server says whether this is one.
            // Only prepared, never run.
            let probe = conn.prep(format!("select exists (\n{sql}\n)")).await?;
            conn.close(probe).await?;
        }
        let statement = conn.prep(sql).await?;
        if usize::from(statement.num_params()) != params.len() {
            bail!(
                "the query takes {} parameters, {} given",
                statement.num_params(),
                params.len()
            );
        }
        let cells: Vec<Cell> = params.iter().map(parameter).collect();
        let cells = if cells.is_empty() {
            Params::Empty
        } else {
            Params::Positional(cells)
        };
        let mut rows = conn.exec_iter(statement, cells).await?;
        if !self.layers.queries_only {
            // Only reachable from tests that turn the layer off.
            let n = rows.affected_rows();
            rows.drop_result().await?;
            return Ok(vec![json!({ "rows_affected": n })]);
        }
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            if out.len() == self.config.max_rows {
                return Err(Abandoned(self.config.max_rows).into());
            }
            let columns = row.columns();
            let object = columns
                .iter()
                .zip(row.unwrap())
                .map(|(c, cell)| (c.name_str().into_owned(), json_value(c, cell)))
                .collect();
            out.push(Value::Object(object));
        }
        Ok(out)
    }
}

/// A query stopped before its last row.
#[derive(Debug)]
struct Abandoned(usize);

impl std::fmt::Display for Abandoned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", super::too_many_rows(self.0))
    }
}

impl std::error::Error for Abandoned {}

/// Connection options from a `mysql://` (or `mariadb://`) URL. `sslmode` is
/// Hunt's: TLS is verified unless the URL says `sslmode=disable`.
fn options(config: &DataSourceConfig, url: &str) -> Result<Opts> {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let base = match base.strip_prefix("mariadb://") {
        Some(rest) => format!("mysql://{rest}"),
        None => base.to_string(),
    };
    let mut tls = true;
    let mut rest: Vec<&str> = Vec::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.strip_prefix("sslmode=") {
            Some("disable") => tls = false,
            Some("require" | "verify-full") => {}
            Some(other) => bail!("sslmode={other} is not supported: use require or disable"),
            None => rest.push(pair),
        }
    }
    let url = if rest.is_empty() {
        base
    } else {
        format!("{base}?{}", rest.join("&"))
    };
    // The error could quote the URL, which holds the password.
    let opts = Opts::from_url(&url).map_err(|_| anyhow!("invalid connection URL"))?;
    let ssl = if tls {
        Some(tls_options(config)?)
    } else {
        None
    };
    Ok(OptsBuilder::from_opts(opts)
        .ssl_opts(ssl)
        .prefer_socket(false)
        .into())
}

/// The operating system's trust store, plus `tls_ca_file`.
fn tls_options(config: &DataSourceConfig) -> Result<SslOpts> {
    let mut usable = rustls::RootCertStore::empty();
    // One certificate rustls cannot read would fail the whole connection.
    let mut roots: Vec<_> = rustls_native_certs::load_native_certs()
        .certs
        .into_iter()
        .filter(|c| usable.add(c.clone()).is_ok())
        .map(|c| c.to_vec().into())
        .collect();
    if let Some(file) = &config.tls_ca_file {
        roots.push(
            std::fs::read(file)
                .with_context(|| format!("cannot read {}", file.display()))?
                .into(),
        );
    }
    Ok(SslOpts::default()
        .with_root_certs(roots)
        .with_disable_built_in_roots(true))
}

/// What the account may do that a read-only Data Source must not allow, from
/// its own grants and those of every role it can take.
async fn write_privileges(conn: &mut Conn, maria: bool) -> Result<Vec<String>> {
    let mut grants: Vec<String> = conn.query("show grants for current_user()").await?;
    let mut roles: Vec<String> = grants.iter().flat_map(|g| granted_roles(g)).collect();
    if maria {
        // MariaDB shows a role's grants, and those of the roles within it,
        // only while the role is active.
        let active: Option<Option<String>> = conn.query_first("select current_role()").await?;
        for role in &roles {
            let cannot_see = || format!("cannot see what the role {role} may do");
            conn.query_drop(format!("set role {role}"))
                .await
                .with_context(cannot_see)?;
            let more: Vec<String> = conn
                .query("show grants for current_role()")
                .await
                .with_context(cannot_see)?;
            grants.extend(more);
        }
        let active = active
            .flatten()
            .map_or("none".into(), |r| format!("`{}`", r.replace('`', "``")));
        conn.query_drop(format!("set role {active}")).await?;
    } else {
        let mut next = 0;
        // Roles can be granted to roles.
        while let Some(role) = roles.get(next).cloned() {
            let more: Vec<String> = conn
                .query(format!("show grants for current_user() using {role}"))
                .await
                .with_context(|| format!("cannot see what the role {role} may do"))?;
            for r in more.iter().flat_map(|g| granted_roles(g)) {
                if !roles.contains(&r) {
                    roles.push(r);
                }
            }
            grants.extend(more);
            next += 1;
        }
    }
    let mut out: Vec<String> = grants.iter().flat_map(|g| forbidden(g)).collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// Splits `text` at `separator` outside quotes and parentheses.
fn split_top<'a>(text: &'a str, separator: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0, None);
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '`' | '\'' | '"') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, _) if depth == 0 && i >= start && text[i..].starts_with(separator) => {
                parts.push(&text[start..i]);
                start = i + separator.len();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The roles in a `GRANT role, role TO user` line.
fn granted_roles(grant: &str) -> Vec<String> {
    let Some(body) = grant.strip_prefix("GRANT ") else {
        return Vec::new();
    };
    if split_top(body, " ON ").len() > 1 {
        return Vec::new();
    }
    split_top(split_top(body, " TO ")[0], ",")
        .iter()
        .map(|r| r.trim().to_string())
        .collect()
}

/// The privileges in a `GRANT ... ON ...` line that are not only for reading.
fn forbidden(grant: &str) -> Vec<String> {
    let Some(body) = grant.strip_prefix("GRANT ") else {
        return Vec::new();
    };
    let parts = split_top(body, " ON ");
    let [privileges, rest, ..] = parts.as_slice() else {
        return Vec::new();
    };
    let on = split_top(rest, " TO ")[0].trim();
    let mut out: Vec<String> = split_top(privileges, ",")
        .iter()
        // `UPDATE (`name`)` is UPDATE on one column.
        .map(|p| p.split('(').next().unwrap_or(p).trim())
        .filter(|p| !READ_PRIVILEGES.contains(p))
        .map(|p| format!("{p} on {on}"))
        .collect();
    if rest.contains("WITH GRANT OPTION") {
        out.push(format!("GRANT OPTION on {on}"));
    }
    out
}

/// Numbers stay numbers, because `LIMIT ?` takes nothing else. The rest is
/// text the server converts to the type the query expects.
fn parameter(v: &Value) -> Cell {
    match v {
        Value::Null => Cell::NULL,
        Value::Bool(b) => Cell::Int(i64::from(*b)),
        Value::String(s) => Cell::Bytes(s.clone().into_bytes()),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => Cell::Int(i),
            (_, Some(u), _) => Cell::UInt(u),
            (_, _, Some(f)) => Cell::Double(f),
            _ => Cell::Bytes(n.to_string().into_bytes()),
        },
        other => Cell::Bytes(other.to_string().into_bytes()),
    }
}

/// A cell the way Postgres' `row_to_json` would show it.
fn json_value(column: &Column, cell: Cell) -> Value {
    use ColumnType as T;
    let kind = column.column_type();
    match cell {
        Cell::NULL => Value::Null,
        Cell::Int(i) => json!(i),
        Cell::UInt(u) => json!(u),
        // The shortest text of the 32-bit value, not its 64-bit neighbour's.
        Cell::Float(f) => f
            .to_string()
            .parse::<f64>()
            .map_or(Value::Null, |f| json!(f)),
        Cell::Double(f) => json!(f),
        Cell::Date(y, mo, d, ..) if kind == T::MYSQL_TYPE_DATE => {
            json!(format!("{y:04}-{mo:02}-{d:02}"))
        }
        Cell::Date(y, mo, d, h, mi, s, us) => {
            let zone = if kind == T::MYSQL_TYPE_TIMESTAMP {
                "+00:00"
            } else {
                ""
            };
            json!(format!(
                "{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}{}{zone}",
                fraction(us)
            ))
        }
        Cell::Time(negative, days, h, mi, s, us) => {
            let sign = if negative { "-" } else { "" };
            let hours = days * 24 + u32::from(h);
            json!(format!("{sign}{hours:02}:{mi:02}:{s:02}{}", fraction(us)))
        }
        Cell::Bytes(bytes) => match kind {
            T::MYSQL_TYPE_JSON => serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
            T::MYSQL_TYPE_DECIMAL | T::MYSQL_TYPE_NEWDECIMAL => {
                let text = String::from_utf8_lossy(&bytes);
                serde_json::from_str(&text).unwrap_or_else(|_| json!(text))
            }
            T::MYSQL_TYPE_BIT => json!(bytes.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b))),
            _ if column.character_set() == BINARY
                && column.flags().contains(ColumnFlags::BINARY_FLAG) =>
            {
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                json!(format!("\\x{hex}"))
            }
            _ => json!(String::from_utf8_lossy(&bytes)),
        },
    }
}

fn fraction(micros: u32) -> String {
    match micros {
        0 => String::new(),
        n => format!(".{n:06}").trim_end_matches('0').to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_that_only_read() {
        for g in [
            "GRANT USAGE ON *.* TO `ro`@`%`",
            "GRANT USAGE ON *.* TO `ro`@`%` IDENTIFIED BY PASSWORD '*A ON B'",
            "GRANT SELECT, SHOW VIEW ON `shop`.* TO `ro`@`%`",
            "GRANT SELECT (`a`, `INSERT ON x`) ON `shop`.`t` TO `ro`@`%`",
            "GRANT `reader`@`%` TO `ro`@`%`",
            "SET DEFAULT ROLE `reader` FOR `ro`@`%`",
        ] {
            assert_eq!(forbidden(g), Vec::<String>::new(), "{g}");
        }
    }

    #[test]
    fn grants_that_write() {
        for (g, why) in [
            (
                "GRANT ALL PRIVILEGES ON *.* TO `root`@`%` WITH GRANT OPTION",
                "ALL PRIVILEGES on *.*; GRANT OPTION on *.*",
            ),
            (
                "GRANT SELECT, INSERT, DELETE ON `shop`.* TO `rw`@`%`",
                "INSERT on `shop`.*; DELETE on `shop`.*",
            ),
            (
                "GRANT SELECT, UPDATE (`a`, `b`) ON `shop`.`t` TO `rw`@`%`",
                "UPDATE on `shop`.`t`",
            ),
            (
                "GRANT EXECUTE ON `shop`.* TO `x`@`%`",
                "EXECUTE on `shop`.*",
            ),
            ("GRANT SELECT, FILE ON *.* TO `x`@`%`", "FILE on *.*"),
            ("GRANT PROXY ON ``@`` TO `root`@`%`", "PROXY on ``@``"),
        ] {
            assert_eq!(forbidden(g).join("; "), why, "{g}");
        }
    }

    #[test]
    fn roles() {
        assert_eq!(
            granted_roles("GRANT `a`@`%`,`b TO c`@`%` TO `u`@`%`"),
            ["`a`@`%`", "`b TO c`@`%`"]
        );
        assert!(granted_roles("GRANT SELECT ON `d`.* TO `u`@`%`").is_empty());
    }

    #[test]
    fn urls() {
        let config: DataSourceConfig = toml::from_str("").unwrap();
        let plain = options(&config, "mariadb://u:p@db:3307/shop?sslmode=disable").unwrap();
        assert!(plain.ssl_opts().is_none());
        assert_eq!((plain.tcp_port(), plain.db_name()), (3307, Some("shop")));
        assert!(
            options(&config, "mysql://u:p@db/shop")
                .unwrap()
                .ssl_opts()
                .is_some()
        );
        let e = options(&config, "mysql://u:hunter2@db:x/shop").unwrap_err();
        assert!(!format!("{e:#}").contains("hunter2"));
    }
}
